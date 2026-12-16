//! Detached `proof run`: `run --detach` and `[proof] run_on_push` start
//! `aethyme broker advanced proof run` in its own process group with null
//! stdin and a log under `.aethyme/logs/`, and never wait for it.
//! `AETHYME_PROOF_BACKGROUND=0` (and the test/worker suppression shared with
//! other background jobs) keeps it from starting.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::config::ProofConfig;

pub const BACKGROUND_ENV: &str = "AETHYME_PROOF_BACKGROUND";

pub(super) fn program() -> Option<PathBuf> {
    std::env::var_os("AETHYME_BIN")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

/// Start a detached run for `session_id` at `head`.
pub fn spawn_detached(main_root: &Path, session_id: i64, head: Option<&str>) -> Result<(), String> {
    if !crate::background_config::enabled(BACKGROUND_ENV)
        || crate::gc::background_process_is_suppressed()
    {
        return Err("background work is suppressed in this environment".into());
    }
    let program = program().ok_or("cannot locate the aethyme executable")?;
    let logs = main_root.join(".aethyme/logs");
    let log_path = logs.join(format!("proof-run-s{session_id}.log"));
    let log = std::fs::create_dir_all(&logs)
        .and_then(|()| std::fs::File::create(&log_path))
        .and_then(|file| Ok((file.try_clone()?, file)))
        .map_err(|error| format!("cannot write {}: {error}", log_path.display()))?;
    let mut command = std::process::Command::new(program);
    command
        .args(["broker", "advanced", "proof", "run", "--session"])
        .arg(session_id.to_string());
    if let Some(head) = head {
        command.args(["--head", head]);
    }
    command
        .arg("--json")
        .current_dir(main_root)
        .stdin(std::process::Stdio::null())
        .stdout(log.0)
        .stderr(log.1);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own group: the run outlives this command and is not signalled with it.
        command.process_group(0);
    }
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("cannot start proof run: {error}"))
}

/// The `proof_run` field of `broker push --json`. Never fails the push.
pub fn on_push(main_root: &Path, session_id: i64, head: &str) -> Value {
    match ProofConfig::load(main_root) {
        Err(error) => {
            json!({"status": "skipped", "reason": format!("cannot read [proof]: {error}")})
        }
        Ok(config) if !config.enabled => json!({"status": "disabled"}),
        Ok(config) if !config.run_on_push => {
            json!({"status": "disabled", "reason": "[proof] run_on_push is false"})
        }
        Ok(_) => match spawn_detached(main_root, session_id, Some(head)) {
            Ok(()) => json!({"status": "spawned"}),
            Err(reason) => json!({"status": "skipped", "reason": reason}),
        },
    }
}
