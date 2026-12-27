//! The pre-commit shim's target.

use super::*;

/// The pre-commit shim's target: run the cost≤1 gates whose triggers
/// match the staged files, in the checkout the commit is happening in.
/// No gates config, or no matching gates, is an instant pass; the first
/// failing gate blocks the commit and is named in the error. Successful
/// gate output stays quiet; a failing gate's complete stdout and stderr
/// are replayed before the actionable error.
/// Explain a gate failure that a missing dependency directory would cause.
///
/// Reported in #137: an agent followed the documented workflow into a broker
/// worktree, `start` warned that the repository declares gates but no
/// dependency preparation, and the first commit then failed in `pnpm exec
/// prettier` with `node_modules missing`. The warning was correct and useless
/// at that moment, because nothing repeated it where the failure happened.
///
/// Names only what is observably absent here and present in the primary
/// checkout; it never claims to know what a gate requires.
fn unprepared_worktree_note(main_root: &Path, worktree: &Path) -> String {
    if main_root == worktree {
        return String::new();
    }
    let Ok(entries) = std::fs::read_dir(main_root) else {
        return String::new();
    };
    let repo = GitRepo::discover(main_root).ok();
    let mut absent = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') || worktree.join(name).exists() {
            continue;
        }
        if repo.as_ref().is_some_and(|repo| repo.path_is_ignored(name)) {
            absent.push(name.to_string());
        }
        if absent.len() >= 4 {
            break;
        }
    }
    if absent.is_empty() {
        return String::new();
    }
    absent.sort();
    format!(
        "\nThis worktree lacks ignored path(s) the primary checkout has: {}. \
         If the gate needs them, declare preparation in .aethyme/prepare.toml \
         or run the repository's setup here; `aethyme broker submit prepare status \
         --session <id>` reports what is known.",
        absent.join(", ")
    )
}

pub fn run_pre_commit(cwd: &Path) -> Result<(), HooksError> {
    let checkout = GitRepo::discover(cwd)?;
    let main_root = checkout.main_root()?;
    let session_id = enforce_protected_branch_session(&checkout, &main_root)?;
    if let Some(session_id) = session_id {
        let broker = crate::Broker::open_snapshot(cwd).map_err(|error| {
            HooksError::PreparationInspection {
                reason: error.to_string(),
            }
        })?;
        let status = broker.preparation_status(session_id).map_err(|error| {
            HooksError::PreparationInspection {
                reason: error.to_string(),
            }
        })?;
        if status.hook_required && status.state != crate::PreparationState::Current {
            return Err(HooksError::PreparationRequired {
                session_id,
                state: status.state.as_str().into(),
                reason: status.reason,
            });
        }
    }
    let gates = match load_gates(&main_root) {
        // No config = no commit-time policy. A *broken* config still
        // blocks: silently skipping validation would be worse.
        Err(GateConfigError::Missing(_)) => return Ok(()),
        other => other?,
    };
    let prepare = crate::preparation::load_config(&main_root)
        .map_err(|error| HooksError::GatePolicy(Box::new(error.into())))?;
    let policy = crate::broker::gate_trust::GatePolicy::from_parts(&gates, prepare.as_ref());
    let cheap: Vec<_> = gates
        .into_iter()
        .filter(|gate| gate.cost <= PRE_COMMIT_MAX_COST)
        .collect();
    let staged = checkout.staged_files()?;
    let selections = select_gates(&cheap, &staged);
    if !selections.is_empty() {
        // The hook runs the main checkout's gates through `sh -c`: the same
        // repository-defined commands the broker refuses until trusted.
        crate::broker::gate_trust::require_trusted_standalone(&main_root, &policy)
            .map_err(|error| HooksError::GatePolicy(Box::new(error)))?;
    }
    // load_gates sorts cheap-first, so selections run in cost order.
    for selection in selections {
        let gate = selection.gate;
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(&gate.command)
            .current_dir(checkout.root())
            .output()
            .map_err(io_err(checkout.root()))?;
        if !output.status.success() {
            replay_gate_output(&output)?;
            return Err(HooksError::GateFailed {
                gate: gate.name.clone(),
                code: output.status.code().unwrap_or(-1),
                unprepared: unprepared_worktree_note(&main_root, checkout.root()),
            });
        }
    }
    Ok(())
}

fn replay_gate_output(output: &std::process::Output) -> Result<(), HooksError> {
    use std::io::Write;

    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    stdout
        .write_all(&output.stdout)
        .and_then(|()| stdout.flush())
        .map_err(|source| HooksError::ReplayOutput {
            stream: "stdout",
            source,
        })?;

    let stderr = std::io::stderr();
    let mut stderr = stderr.lock();
    stderr
        .write_all(&output.stderr)
        .and_then(|()| stderr.flush())
        .map_err(|source| HooksError::ReplayOutput {
            stream: "stderr",
            source,
        })?;
    Ok(())
}
