use super::*;

pub(super) fn run_shim(call: &ShimCall) -> u8 {
    if call.hops >= MAX_HOPS {
        eprintln!(
            "{}: aethyme launcher shims passed this call on {} times without reaching the real \
             tool; check `aethyme mcp intercept status` (a stale shim directory on PATH?)",
            call.name, call.hops
        );
        record(call, "intercept", "hop_limit", None);
        return 127;
    }
    let file = match &call.compiled {
        Some(Ok(file)) => Some(file),
        Some(Err(code)) => {
            // A missing match file only means interception is off.
            if *code != "match_file_absent" {
                record(call, "intercept", "match_file_error", Some(*code));
            }
            None
        }
        None => None,
    };
    let decision = decide(&ShimInput {
        name: &call.name,
        args: &call.rest,
        file,
        guard: call.guard,
        interactive: call.interactive,
        path_env: call.path_env.as_deref(),
        self_exe: call.self_exe.as_deref(),
    });
    match decision {
        Decision::PassThrough { real, note } => {
            if let Some(note) = note {
                eprintln!("{note}");
                record(call, "intercept", "declined", None);
            }
            pass_through(call, &real)
        }
        Decision::NotFound => {
            eprintln!("{}: command not found", call.name);
            127
        }
        Decision::HandOff {
            entry,
            fallback,
            caller_args,
            caller_package,
        } => {
            let Some(self_exe) = &call.self_exe else {
                return 127;
            };
            let mut command = Command::new(self_exe);
            command
                .arg0("aethyme")
                .args(["mcp", "connect", entry.as_str()]);
            if caller_args > 0 {
                command.arg("--caller-args").arg(caller_args.to_string());
            }
            if let Some(package) = &caller_package {
                command.arg("--caller-package").arg(package);
            }
            match &fallback {
                Some(real) => {
                    command
                        .args(["--fallback", "--"])
                        .arg(real)
                        .args(&call.rest);
                }
                None if caller_args > 0 => {
                    command
                        .arg("--")
                        .args(&call.rest[call.rest.len() - caller_args..]);
                }
                None => {}
            }
            command
                .env(GUARD_ENV, "1")
                .env(DEPTH_ENV, (call.depth + 1).to_string());
            let shim_dir = file.and_then(|file| file.shim_dir.as_deref());
            if let Some(path) = strip_path(call.path_env.as_deref(), shim_dir) {
                command.env("PATH", path);
            }
            record(
                call,
                &entry,
                if fallback.is_some() {
                    "handoff"
                } else {
                    "handoff_without_fallback"
                },
                None,
            );
            let error = command.exec();
            record(call, &entry, "handoff_failed", Some("exec_failed"));
            eprintln!("aethyme mcp: {entry}: could not hand off to connect: {error}");
            match fallback {
                Some(real) => pass_through(call, &real),
                None => 127,
            }
        }
    }
}

/// Exec the real tool. Arguments, environment (plus the hop counter),
/// stdio and exit status are the real tool's. Rust starts every program
/// with SIGPIPE ignored and `Command` restores the default disposition in
/// the new image, so a parent's deliberately ignored SIGPIPE is not kept.
pub(super) fn pass_through(call: &ShimCall, real: &Path) -> u8 {
    let error = Command::new(real)
        .arg0(&call.argv0)
        .args(&call.rest)
        .env(HOPS_ENV, next_hops(std::process::id(), call.hops))
        .exec();
    eprintln!("{}: {error}", call.name);
    126
}

/// Best effort; never prints on success or failure (the shim's stderr
/// belongs to the launcher).
pub(super) fn record(call: &ShimCall, name: &str, outcome: &str, reason: Option<&str>) {
    let Some(directory) = &call.host else {
        return;
    };
    let mut phases = BTreeMap::new();
    phases.insert(
        "shim_us".to_string(),
        u64::try_from(call.started.elapsed().as_micros()).unwrap_or(u64::MAX),
    );
    // Best effort, and silent: the shim's stderr belongs to the launcher.
    if let Err(_unrecorded) = telemetry::append(
        directory,
        &Event {
            at_ms: telemetry::now_ms(),
            command: "intercept".into(),
            name: name.to_string(),
            outcome: outcome.into(),
            reason: reason.map(str::to_string),
            copy: None,
            key: None,
            phases_ms: phases,
            shadowed: false,
            fallback: false,
            warnings: Vec::new(),
        },
    ) {
        // Nothing more to do: a shim never prints on its own behalf.
    }
}
