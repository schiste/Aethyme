//! The pre-push shim's target.

use super::*;

/// Shared-metadata publication boundary. Git supplies one four-field line per
/// ref update on stdin; only updates to configured/default shared branches are
/// guarded. Coordinated broker operations carry both operation and session IDs.
pub fn run_pre_push(cwd: &Path, updates: &str) -> Result<(), HooksError> {
    let checkout = GitRepo::discover(cwd)?;
    let main_root = checkout.main_root()?;
    let activated = checkout
        .git_common_dir()?
        .join(crate::init::ACTIVATION_MARKER_RELPATH)
        .is_file()
        || main_root.join(crate::BROKER_DB_RELPATH).exists();
    if !activated {
        return Ok(());
    }

    let protected = protected_branches(&checkout);
    let mut protected_updates = updates
        .lines()
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            let remote_ref = fields.get(2)?.strip_prefix("refs/heads/")?;
            protected
                .contains(remote_ref)
                .then(|| format!("refs/heads/{remote_ref}"))
        })
        .collect::<Vec<_>>();
    protected_updates.sort();
    protected_updates.dedup();
    if protected_updates.is_empty() {
        return Ok(());
    }

    if push_is_a_running_coordinated_write(&main_root) {
        return Ok(());
    }

    if let Ok(reason) = std::env::var("AETHYME_BROKER_BREAK_GLASS_REASON")
        && !reason.trim().is_empty()
    {
        let payload = serde_json::json!({
            "protected_refs": protected_updates,
            "reason_bytes": reason.len(),
            "reason_digest": format!("{:x}", Sha256::digest(reason.as_bytes())),
        })
        .to_string();
        // Break-glass exists for when the broker is broken, so an audit write
        // that fails must not block the push; it must still be visible.
        match BrokerStore::open_in_repo(&main_root) {
            Ok(mut store) => crate::warn_unrecorded(
                "record the break-glass push audit event",
                store.append_event("hook.pre_push.break_glass", None, Some(&payload)),
            ),
            Err(error) => crate::warn_unrecorded::<(), _>(
                "open the broker store to record the break-glass push audit event",
                Err(error),
            ),
        }
        return Ok(());
    }

    Err(HooksError::ProtectedPush {
        refs: protected_updates.join(", "),
    })
}

/// Whether this push runs inside a coordinated broker write.
///
/// The environment only names the operation; the journal is what vouches for
/// it. Anyone can export the two variables, so the operation must exist,
/// belong to the named session, be running, and not be a read.
fn push_is_a_running_coordinated_write(main_root: &Path) -> bool {
    let id = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.trim().parse::<i64>().ok())
            .filter(|id| *id > 0)
    };
    let Some(operation_id) = id("AETHYME_BROKER_OPERATION_ID") else {
        warn_unproved_coordinated_push("operation_id_missing_or_invalid");
        return false;
    };
    let Some(session_id) = id("AETHYME_BROKER_SESSION_ID") else {
        warn_unproved_coordinated_push("session_id_missing_or_invalid");
        return false;
    };
    let store = match BrokerStore::open_in_repo(main_root) {
        Ok(store) => store,
        Err(error) => {
            crate::warn_unrecorded::<(), _>(
                "open the broker store to verify the running coordinated push",
                Err(error),
            );
            return false;
        }
    };
    let operation = match store.coordinated_operation(operation_id) {
        Ok(operation) => operation,
        Err(error) => {
            crate::warn_unrecorded::<(), _>(
                "read the operation journal to verify the running coordinated push",
                Err(error),
            );
            return false;
        }
    };
    let Some(operation) = operation else {
        warn_unproved_coordinated_push("operation_row_missing");
        return false;
    };
    if operation.session_id != session_id {
        warn_unproved_coordinated_push("session_mismatch");
        return false;
    }
    if operation.status != crate::OperationStatus::Running {
        warn_unproved_coordinated_push("operation_not_running");
        return false;
    }
    if operation.effect == crate::OperationEffect::Read {
        warn_unproved_coordinated_push("read_effect");
        return false;
    }
    true
}

fn warn_unproved_coordinated_push(reason: &'static str) {
    eprintln!("warning: Aethyme pre-push could not verify coordinated push ({reason})");
}

pub(super) fn adopt_command(worktree: &str, staged: &[String]) -> String {
    let mut command = format!(
        "aethyme broker start --adopt {} --task \"<task>\" --short-name \"<short name>\"",
        sh_quote(worktree)
    );
    for path in staged {
        command.push_str(" --path ");
        command.push_str(&sh_quote(path));
    }
    command
}
