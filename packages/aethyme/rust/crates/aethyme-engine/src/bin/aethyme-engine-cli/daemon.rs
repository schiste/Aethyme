//! Writing a map into the graph store.

use super::*;

// daemon subcommand — start/stop/status/serve. Dispatches to the library
// in crate::daemon. Lifecycle helpers (fork via Command + setsid pre_exec,
// pidfile management, kill via libc) live here because they're shell-tied
// concerns rather than core engine concerns.

#[cfg(unix)]
pub(super) fn run_daemon_subcommand(
    args: &[String],
    no_cache: bool,
    fragment_mode: FragmentBuildMode,
) -> Result<(), String> {
    if args.is_empty() {
        return Err(
            "usage: aethyme-engine-cli daemon <serve|start|stop|status> --repo <path>".to_string(),
        );
    }
    let action = &args[0];
    let repo_str = read_option(args, "--repo")?;
    let repo = PathBuf::from(&repo_str);
    if !repo.is_dir() {
        return Err(format!("--repo path is not a directory: {repo_str}"));
    }

    match action.as_str() {
        "serve" => daemon_serve_action(&repo, no_cache, fragment_mode, args),
        "start" => daemon_start_action(&repo, no_cache, fragment_mode, args),
        "stop" => daemon_stop_action(&repo),
        "status" => daemon_status_action(&repo),
        other => Err(format!("daemon: unknown action {other:?}")),
    }
}

#[cfg(unix)]
fn parse_daemon_idle_timeout(args: &[String]) -> Result<std::time::Duration, String> {
    if let Ok(value) = read_option(args, "--idle-timeout") {
        let secs: u64 = value
            .trim()
            .parse()
            .map_err(|e| format!("--idle-timeout: {e}"))?;
        return Ok(std::time::Duration::from_secs(secs));
    }
    Ok(std::time::Duration::from_secs(
        aethyme_engine::daemon::DEFAULT_IDLE_TIMEOUT_SECONDS,
    ))
}

#[cfg(unix)]
fn daemon_serve_action(
    repo: &Path,
    _no_cache: bool,
    _fragment_mode: FragmentBuildMode,
    args: &[String],
) -> Result<(), String> {
    let inherited_pin =
        aethyme_engine::daemon::RuntimeBundlePin::take_inherited_from_environment()?;
    let _runtime_pin = match inherited_pin {
        Some(pin) => Some(pin),
        None => aethyme_engine::daemon::RuntimeBundlePin::for_current_executable(
            &aethyme_engine::daemon::runtime_build_identity(),
        )?,
    };
    let idle_timeout = parse_daemon_idle_timeout(args)?;
    let config = aethyme_engine::daemon::DaemonConfig::new(repo.to_path_buf())
        .with_idle_timeout(idle_timeout);
    aethyme_engine::daemon::serve_forever(config)
}

#[cfg(unix)]
fn daemon_start_action(
    repo: &Path,
    _no_cache: bool,
    _fragment_mode: FragmentBuildMode,
    args: &[String],
) -> Result<(), String> {
    let self_path = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let runtime_pin = aethyme_engine::daemon::RuntimeBundlePin::for_current_executable(
        &aethyme_engine::daemon::runtime_build_identity(),
    )?;
    let serve_exe = runtime_pin
        .as_ref()
        .map(aethyme_engine::daemon::RuntimeBundlePin::engine_path)
        .unwrap_or(self_path);
    let opts = aethyme_engine::daemon::StartOptions {
        idle_timeout: read_option(args, "--idle-timeout").ok(),
    };
    match aethyme_engine::daemon::start_detached_with_runtime_pin(
        repo,
        &serve_exe,
        &opts,
        runtime_pin.as_ref(),
    )? {
        aethyme_engine::daemon::StartOutcome::AlreadyRunning(pid) => {
            eprintln!("engine daemon already running (pid {pid})");
        }
        aethyme_engine::daemon::StartOutcome::Spawned(child) => {
            let log_path = aethyme_engine::daemon::logfile_path_for(repo);
            eprintln!(
                "engine daemon spawned (pid {}, log {})\n  opening redb graph store before listening",
                child.id(),
                log_path.display()
            );
        }
    }
    Ok(())
}
