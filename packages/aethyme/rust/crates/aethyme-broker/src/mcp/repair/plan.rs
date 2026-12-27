use super::*;

/// Plan one file's findings against its current text.
pub(super) fn plan(
    set: &MatchSet,
    target: &Target,
    text: &str,
    options: &Options,
) -> Result<(Vec<Finding>, usize, usize), String> {
    let servers = servers_of(target.kind, text)?;
    let mut findings = Vec::new();
    let mut already_managed = 0;
    for server in &servers {
        let argv = &server.location.argv;
        if is_connect(argv) {
            let program = Path::new(&argv[0]);
            if program.is_absolute() && !is_executable_file(program) {
                // A connect entry whose aethyme moved: point it at the
                // current one, arguments unchanged.
                let mut location = server.location.clone();
                location.new_args = argv[1..].to_vec();
                let (state, reason) = writable_state(target, options);
                findings.push(Finding {
                    agent: target.kind.agent(),
                    file: target.path.clone(),
                    scope: server.scope.clone(),
                    server: server.location.server.clone(),
                    entry: argv.get(3).cloned().unwrap_or_default(),
                    program: "aethyme".into(),
                    matched_kind: "connect",
                    matched: String::new(),
                    repair: RepairMode::Auto,
                    state,
                    reason: reason.or(Some("stale_aethyme_path")),
                    location,
                });
            } else {
                already_managed += 1;
            }
            continue;
        }
        let Some(found) = set.managed_match(argv) else {
            continue;
        };
        let mut location = server.location.clone();
        let (state, reason) = match set.route(&found) {
            Route::Decline(reason) => ("report_only", Some(reason)),
            Route::Connect { caller_args, .. } if !argv.ends_with(&caller_args) => {
                // The fallback must end with the caller's arguments; a
                // `sh -c` string does not.
                ("report_only", Some("arguments_not_suffix"))
            }
            Route::Connect {
                caller_args,
                caller_package,
            } => {
                location.new_args = super::super::caller::connect_args(
                    &found.name,
                    &caller_args,
                    caller_package.as_deref(),
                    argv,
                );
                finding_state(target, &found, options)
            }
        };
        findings.push(Finding {
            agent: target.kind.agent(),
            file: target.path.clone(),
            scope: server.scope.clone(),
            server: server.location.server.clone(),
            entry: found.name.clone(),
            program: program_basename(argv),
            matched_kind: found.kind,
            matched: found.matched.clone(),
            repair: found.repair,
            state,
            reason,
            location,
        });
    }
    Ok((findings, servers.len(), already_managed))
}
