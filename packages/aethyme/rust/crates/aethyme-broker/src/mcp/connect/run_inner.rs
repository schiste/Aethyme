use super::*;

pub(super) fn run_inner(args: &[String]) -> u8 {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("aethyme mcp connect: {message}");
            if let Some(fallback) = scan_fallback(args) {
                let name = entry_name(args);
                Recorder::new(&name).record("fallback", Some("usage"), None, true);
                return exec_fallback(&name, &fallback);
            }
            eprintln!("Run `aethyme mcp --help` for usage.");
            return exit_status::USAGE;
        }
    };
    assert!(!injected_panic(), "injected connect panic (test seam)");
    let mut recorder = Recorder::new(&parsed.name);
    let caller = match Caller::current(parsed.from_worktree) {
        Ok(caller) => caller,
        Err(error) => {
            return fail(
                &parsed,
                &recorder,
                "caller_cwd_unavailable",
                &format!("the current directory is unavailable: {error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    if let Some(error) = &caller.key_secret_error {
        eprintln!(
            "aethyme mcp: {}: the per-host key secret is unusable ({error}); this key is \
             private to this process and nothing will be shared",
            parsed.name
        );
        recorder.warnings.push("key_secret_unavailable".into());
    }
    let checkouts = GitCheckouts;
    let phase = Instant::now();
    // Only the requested entry is validated.
    let sources = Sources::discover(&caller.cwd);
    // The checkout the caller works in: all a hub that resolves configuration
    // itself is told about where this agent is.
    let repo_root = sources.repository.as_ref().map(|(root, _)| root.clone());
    let loaded = config::load(&sources, &checkouts, Some(parsed.name.as_str()));
    recorder.phases.insert(
        "config_load".into(),
        u64::try_from(phase.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    if loaded.shadowed.contains(&parsed.name) {
        recorder.shadowed = true;
        eprintln!(
            "aethyme mcp: {}: the repository's .aethyme/mcp.toml also defines this name; it is \
             ignored and the host entry is used",
            parsed.name
        );
    }
    let Some(entry) = loaded.find(&parsed.name) else {
        let errors: Vec<String> = loaded
            .errors_for(&parsed.name)
            .map(ToString::to_string)
            .collect();
        let (code, message) = if errors.is_empty() {
            let files: Vec<String> = loaded
                .files
                .iter()
                .map(|file| file.path.display().to_string())
                .collect();
            (
                "unknown_entry",
                format!(
                    "no MCP entry named {:?} (looked in: {})",
                    parsed.name,
                    if files.is_empty() {
                        "no configuration file could be located".to_string()
                    } else {
                        files.join(", ")
                    }
                ),
            )
        } else {
            ("invalid_entry", errors.join("; "))
        };
        return fail(&parsed, &recorder, code, &message, exit_status::REFUSED);
    };
    if !entry.trusted {
        return fail(
            &parsed,
            &recorder,
            "untrusted_repository_entry",
            &format!(
                "{} is not trusted on this host; review it and run `aethyme mcp trust` in that \
                 repository (any change to the file needs trust again)",
                entry.config_path.display()
            ),
            exit_status::REFUSED,
        );
    }
    // The caller's arguments and package join the entry's argv before the
    // plan, so they are part of the resolved argv and of the key.
    let adjusted;
    // Caller arguments change the argv, which a hub that resolves its own
    // configuration cannot know: those sessions never attach by name.
    let mut by_name_allowed = true;
    let entry = match super::super::caller::scan(args)
        .and_then(|options| super::super::caller::adjust(entry, options))
    {
        Ok(Some(changed)) => {
            adjusted = changed;
            by_name_allowed = false;
            &adjusted
        }
        Ok(None) => entry,
        Err(message) => {
            return fail(
                &parsed,
                &recorder,
                "caller_arguments",
                &message,
                exit_status::USAGE,
            );
        }
    };
    // Caller arguments and `base_args` must not drop or negate a required
    // element: checked on the final argv.
    if let Some((code, message)) =
        super::super::config::required_argv_problem(&entry.argv, &entry.require_argv)
    {
        return fail(&parsed, &recorder, code, &message, exit_status::REFUSED);
    }
    let planned = match key::plan(entry, &caller, &checkouts) {
        // A shared server whose identity cannot be taken starts privately.
        Err(failure)
            if entry.mode == Mode::Shared
                && matches!(
                    failure.code,
                    "entry_directory_identity_failed" | "source_identity_failed"
                ) =>
        {
            eprintln!(
                "aethyme mcp: {}: {} ({}); starting a private server",
                parsed.name, failure.message, failure.code
            );
            recorder
                .warnings
                .push(format!("hub_fallback:{}", failure.code));
            let mut direct = entry.clone();
            direct.mode = Mode::Direct;
            key::plan(&direct, &caller, &checkouts)
        }
        other => other,
    };
    let plan = match planned {
        Ok(plan) => plan,
        Err(failure) => {
            recorder.phases.extend(
                failure
                    .phases_ms
                    .iter()
                    .map(|(name, value)| ((*name).to_string(), *value)),
            );
            return fail(
                &parsed,
                &recorder,
                failure.code,
                &failure.message,
                exit_status::ENVIRONMENT,
            );
        }
    };
    recorder.phases.extend(
        plan.phases_ms
            .iter()
            .map(|(name, value)| ((*name).to_string(), *value)),
    );
    if !plan.resolution.resolved {
        let reason = plan.resolution.reason.unwrap_or("unresolved");
        let message = plan.resolution.message.clone().unwrap_or_default();
        return fail(
            &parsed,
            &recorder,
            reason,
            &message,
            exit_status::ENVIRONMENT,
        );
    }
    if let Err(message) = preflight(&plan) {
        return fail(
            &parsed,
            &recorder,
            "preflight_failed",
            &message,
            exit_status::ENVIRONMENT,
        );
    }
    for note in &plan.notes {
        eprintln!("aethyme mcp: {}: {note}", plan.name);
    }
    eprintln!(
        "aethyme mcp: using {} copy, key {}",
        plan.copy.kind.as_str(),
        plan.key_short
    );
    if plan.copy.kind == CopyKind::Stable
        && let (Some(directory), Some(identity)) =
            (super::super::host_directory(), &plan.resolution.identity)
    {
        let change = telemetry::compare_and_remember(
            &directory,
            &record_name(entry),
            &plan.resolution.argv,
            identity,
        );
        if !change.changes.is_empty() {
            eprintln!(
                "aethyme mcp: {}: the executable changed since it was last resolved ({})",
                plan.name,
                change.changes.join(", ")
            );
        }
    }
    // Validation guarantees both for an HTTP entry.
    let http = match (&entry.http_path, &entry.http_auth) {
        (Some(path), Some(auth)) if plan.transport == Transport::Http => {
            Some((path.clone(), auth.clone()))
        }
        _ => None,
    };
    let route = by_name_allowed.then(|| hub_client::ByNameRoute {
        name: parsed.name.clone(),
        scope: entry.scope,
        repo_root,
        from_worktree: parsed.from_worktree,
    });
    if plan.mode == Mode::Shared {
        let blocked = if entry.require_client_features {
            Some("require_client_features".to_string())
        } else if caller.key_secret_error.is_some() {
            Some("key_secret_unavailable".to_string())
        } else if !plan.key_complete {
            Some("key_incomplete".to_string())
        } else {
            None
        };
        let fallback = match blocked {
            Some(reason) => Some(reason),
            None => {
                // One `hub` event per attempt, written before the session
                // starts (an agent may kill this process at the end).
                recorder.record("hub", None, Some(&plan), false);
                if let Some((path, auth)) = &http {
                    match hub_client::attach_http(
                        &plan,
                        path,
                        auth,
                        hub_client::ATTACH_BUDGET,
                        route.as_ref(),
                    ) {
                        HttpAttach::Done(ended) => {
                            if let Ended::SessionLost(reason) = &ended {
                                recorder.record(
                                    "error",
                                    Some(format!("http_session_lost:{reason}").as_str()),
                                    Some(&plan),
                                    false,
                                );
                            }
                            return ended.code();
                        }
                        HttpAttach::Private(reason) => Some(reason),
                    }
                } else {
                    match hub_client::attach(&plan, hub_client::ATTACH_BUDGET, route.as_ref()) {
                        Attach::Done(code) => return code,
                        Attach::Private(reason) => Some(reason),
                        Attach::Replay {
                            reason,
                            consumed,
                            input,
                        } => {
                            eprintln!(
                                "aethyme mcp: {}: the shared hub cannot serve this client ({reason}); \
                             running a private server",
                                plan.name
                            );
                            recorder.warnings.push(format!("hub_fallback:{reason}"));
                            recorder.record("exec", Some("hub_replay"), Some(&plan), false);
                            return hub_client::replay_private(&plan, &consumed, input);
                        }
                    }
                }
            }
        };
        if let Some(reason) = fallback {
            eprintln!(
                "aethyme mcp: {}: the shared hub is not used ({reason}); starting a private \
                 server",
                plan.name
            );
            recorder.warnings.push(format!("hub_fallback:{reason}"));
        }
    }
    if let Some((path, auth)) = &http {
        // An HTTP server cannot take over this process's stdio: it runs as a
        // child on a free loopback port, bridged like a shared one.
        recorder.record("exec", Some("http_private"), Some(&plan), false);
        let code = super::super::http::run_private(&plan, path, auth);
        // ENVIRONMENT or REFUSED: nothing was bridged, stdin is untouched.
        return match &parsed.fallback {
            Some(fallback) if code == exit_status::ENVIRONMENT || code == exit_status::REFUSED => {
                recorder.record(
                    "exec_failed",
                    Some("http_private_failed"),
                    Some(&plan),
                    true,
                );
                exec_fallback(&parsed.name, fallback)
            }
            _ => code,
        };
    }
    recorder.record("exec", None, Some(&plan), false);
    let mut command = server_command(&plan);
    command.env(super::super::caller::CONNECT_MARKER, &parsed.name);
    let error = command.exec();
    // Only reached when exec failed: one `exec_failed` event corrects the
    // `exec` above (status counts it once, as a failure).
    eprintln!(
        "aethyme mcp: {}: could not start {}: {error}",
        parsed.name, plan.resolution.argv[0]
    );
    recorder.record(
        "exec_failed",
        Some("exec_failed"),
        Some(&plan),
        parsed.fallback.is_some(),
    );
    match &parsed.fallback {
        Some(fallback) => exec_fallback(&parsed.name, fallback),
        None => exit_status::ENVIRONMENT,
    }
}
