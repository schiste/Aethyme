//! Broker, hook and activation state.

use super::*;

pub(super) fn broker_preconditions(main_root: &Path) -> Result<(Vec<i64>, Vec<i64>), String> {
    if !main_root.join(aethyme_broker::BROKER_DB_RELPATH).is_file() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut broker = aethyme_broker::Broker::open_snapshot(main_root)
        .map_err(|error| format!("inspect broker preconditions: {error}"))?;
    let mut sessions = broker
        .store()
        .live_sessions()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|session| session.id)
        .collect::<Vec<_>>();
    sessions.sort_unstable();
    let mut entries = broker
        .store()
        .merge_queue()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|entry| {
            !matches!(
                entry.status,
                aethyme_broker::MergeStatus::Rejected | aethyme_broker::MergeStatus::Superseded
            )
        })
        .map(|entry| entry.id)
        .collect::<Vec<_>>();
    entries.sort_unstable();
    Ok((sessions, entries))
}

pub(super) fn hook_manager_state(
    repo: &aethyme_broker::GitRepo,
) -> Result<HookManagerState, String> {
    let output = Command::new("git")
        .args(["config", "--get", "core.hooksPath"])
        .current_dir(repo.root())
        .output()
        .map_err(|error| format!("inspect core.hooksPath: {error}"))?;
    if output.status.code() == Some(1) {
        return Ok(HookManagerState {
            kind: HookManagerKind::Absent,
            configured_value_sha256: None,
        });
    }
    if !output.status.success() {
        return Err("inspect core.hooksPath failed".into());
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| "core.hooksPath is not valid UTF-8".to_string())?
        .trim()
        .to_string();
    let configured = PathBuf::from(&value);
    let resolved = if configured.is_absolute() {
        configured
    } else {
        repo.root().join(configured)
    };
    let default = repo
        .git_common_dir()
        .map_err(|error| error.to_string())?
        .join("hooks");
    let same = match (resolved.canonicalize(), default.canonicalize()) {
        (Ok(resolved), Ok(default)) => resolved == default,
        _ => resolved == default,
    };
    Ok(HookManagerState {
        kind: if same {
            HookManagerKind::AethymeManaged
        } else {
            HookManagerKind::Foreign
        },
        configured_value_sha256: Some(sha256(value.as_bytes())),
    })
}

pub(super) fn activation_state(
    repo: &aethyme_broker::GitRepo,
) -> Result<(bool, Option<String>), String> {
    let path = repo
        .git_common_dir()
        .map_err(|error| error.to_string())?
        .join(aethyme_broker::init::ACTIVATION_MARKER_RELPATH);
    match std::fs::read(path) {
        Ok(bytes) => Ok((true, Some(sha256(&bytes)))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((false, None)),
        Err(error) => Err(format!("inspect shared activation marker: {error}")),
    }
}

pub(super) fn paths_overlap(left: &str, right: &str) -> bool {
    left == right
        || (left.ends_with('/') && right.starts_with(left))
        || (right.ends_with('/') && left.starts_with(right))
}
