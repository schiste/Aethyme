//! The trusted build of the flight semantics, run by the broker itself.
//!
//! The skill's build command (`lake build`, through its memory guard when it
//! ships one) runs in `semantics/` as a timed child with a scrubbed
//! environment, before every flight session and in `repin-semantics` (after
//! `lake clean`). It executes the skill's own sources, which the agent cannot
//! write; the adapter builds nothing. Span: `proof_semantics_build`.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::config_lane::ProjectLaneConfig;

/// One build step: `argv` in `semantics`, output to `log`, killed at `wall`.
fn step((semantics, log): (&Path, &Path), argv: &[String], wall: Duration) -> Result<(), String> {
    let (program, args) = argv
        .split_first()
        .ok_or("an empty semantics build command")?;
    let home = std::env::var("HOME").unwrap_or_default();
    let path =
        format!("{home}/.elan/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
    let output = std::fs::File::create(log).map_err(|error| error.to_string())?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(semantics)
        .env_clear()
        .env("PATH", path)
        .env("HOME", &home)
        .env("USER", std::env::var("USER").unwrap_or_default())
        .env("LANG", "en_US.UTF-8")
        .env("TMPDIR", std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(output.try_clone().map_err(|error| error.to_string())?)
        .stderr(output);
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot run `{program}`: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(format!(
                    "`{}` failed ({status}); see {}",
                    argv.join(" "),
                    log.display()
                ));
            }
            Ok(None) if started.elapsed() < wall => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                super::guard::kill_group(child.id());
                super::reap::reap(&mut [&mut child], "semantics build");
                return Err(format!(
                    "`{}` timed out; see {}",
                    argv.join(" "),
                    log.display()
                ));
            }
        }
    }
}

/// Build the semantics of `skill_dir` (after a clean when `clean`).
pub(super) fn build(
    (main_root, skill_dir): (&Path, &Path),
    config: &ProjectLaneConfig,
    clean: bool,
) -> Result<(), String> {
    let _span = crate::phase_telemetry::span("proof_semantics_build");
    let semantics = skill_dir.join("semantics");
    let log = main_root.join(".aethyme/run/proof-semantics-build.log");
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let wall = Duration::from_secs(config.budget.max_wall_seconds_per_session);
    if clean {
        let argv = config
            .semantics_clean
            .clone()
            .unwrap_or_else(|| vec!["lake".into(), "clean".into()]);
        step((&semantics, &log), &argv, wall)?;
    }
    let guard = skill_dir.join("scripts/memguard.sh");
    let argv = config.semantics_build.clone().unwrap_or_else(|| {
        let mut argv = vec!["lake".to_string(), "build".to_string()];
        if guard.is_file() {
            argv.splice(0..0, ["bash".to_string(), guard.display().to_string()]);
        }
        argv
    });
    step((&semantics, &log), &argv, wall)
}
