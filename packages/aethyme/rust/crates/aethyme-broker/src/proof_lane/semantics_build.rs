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

/// Ask the skill's memory guard whether a build can run here at all, before
/// anything is deleted, fetched or built. Only when the skill ships
/// `scripts/memguard.sh` and `[proof.flight] semantics_build` is not
/// overridden (the default build runs through that guard). On refusal the
/// error is the probe's first output line. Span: `proof_semantics_probe`.
pub(super) fn probe(
    (main_root, skill_dir): (&Path, &Path),
    config: &ProjectLaneConfig,
) -> Result<(), String> {
    let guard = skill_dir.join("scripts/memguard.sh");
    if config.semantics_build.is_some() || !guard.is_file() {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("proof_semantics_probe");
    let log = main_root.join(".aethyme/run/proof-semantics-probe.log");
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let argv = [
        "bash".to_string(),
        guard.display().to_string(),
        "--probe".to_string(),
    ];
    step(
        (&skill_dir.join("semantics"), &log),
        &argv,
        Duration::from_secs(30),
    )
    .map_err(|error| {
        let first = std::fs::read_to_string(&log).ok().and_then(|text| {
            text.lines()
                .find(|line| !line.trim().is_empty())
                .map(str::to_string)
        });
        first.unwrap_or(error)
    })
}

/// Build the semantics of `skill_dir`. `clean` is the clean path: the whole
/// `.lake` is deleted, packages included (tampered dependencies survive a
/// `lake clean`), the dependencies are fetched afresh (the manifest's pinned
/// revisions, by the build itself, or `[proof.flight] semantics_fetch`), then
/// the build runs.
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
        let lake = semantics.join(".lake");
        match std::fs::symlink_metadata(&lake) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&lake),
            Ok(_) => std::fs::remove_file(&lake),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
        .map_err(|error| format!("cannot delete {}: {error}", lake.display()))?;
        if let Some(argv) = &config.semantics_fetch {
            step((&semantics, &log), argv, wall)?;
        }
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

/// What identifies the semantics now: the git tree hash of its directory
/// itself (plus `-dirty` when tracked files differ from it) and its toolchain.
pub(super) fn key(semantics: &Path) -> (Option<String>, Option<String>) {
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(semantics)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let tree = git(&["rev-parse", "HEAD:./"]).map(|tree| {
        let dirty = git(&["status", "--porcelain", "--untracked-files=no", "--", "."])
            .is_some_and(|status| !status.is_empty());
        if dirty { format!("{tree}-dirty") } else { tree }
    });
    let toolchain = std::fs::read_to_string(semantics.join("lean-toolchain"))
        .ok()
        .map(|text| text.trim().to_string());
    (tree, toolchain)
}
