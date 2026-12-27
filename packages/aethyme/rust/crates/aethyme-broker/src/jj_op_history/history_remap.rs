//! Rewriting workspaces to point at remapped operations.

use super::*;

/// Move every workspace whose recorded operation no head reaches to its
/// rewritten twin; dry: count those that would move. A workspace whose
/// working copy was busy is tried again, up to `settings.remap_attempts`
/// sweeps `settings.remap_gap` apart, so a remap right after an abandon
/// does not leave it unloadable until the next pass.
pub(super) fn remap_all(
    repo: &Path,
    workspaces: &mut [Workspace],
    reachable: &Protected,
    settings: &Settings,
    now: SystemTime,
    summary: &mut TrimSummary,
) {
    summary.workspaces_remapped = 0;
    summary.workspaces_unmapped = 0;
    summary.workspaces_stranded = 0;
    let mut pending: Vec<usize> = (0..workspaces.len())
        .filter(|at| !reachable.operations.contains(&workspaces[*at].operation))
        .collect();
    // Stranded: the operation file is gone (not merely quarantined) and the
    // checkout is old. Nothing of its history is left to keep, and a remap
    // could never find its twin.
    pending.retain(|at| {
        let workspace = &workspaces[*at];
        let gone = |path: PathBuf| {
            matches!(std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        };
        let stranded = !is_root(&workspace.operation)
            && gone(store(repo).join("operations").join(&workspace.operation))
            && gone(quarantine(repo, Kind::Operation).join(&workspace.operation))
            && regular_file(&workspace.checkout())
                .and_then(|metadata| metadata.modified().ok())
                .is_some_and(|modified| {
                    now.duration_since(modified)
                        .is_ok_and(|age| age >= settings.stranded_after)
                });
        if stranded {
            summary.workspaces_stranded += 1;
        }
        !stranded
    });
    if pending.is_empty() {
        return;
    }
    let _span = crate::phase_telemetry::span("jj_op_history_remap");
    let twins = twins(repo, reachable);
    let mut unmapped = 0;
    for attempt in 0..settings.remap_attempts.max(1) {
        if attempt > 0 {
            std::thread::sleep(settings.remap_gap);
        }
        let deadline = Instant::now() + REMAP_BUDGET;
        let mut busy = Vec::new();
        for at in pending {
            let workspace = &mut workspaces[at];
            let moved = match settings.mode {
                Mode::DryRun => {
                    let twin = read_operation(repo, &workspace.operation)
                        .and_then(|operation| operation.twin_key())
                        .and_then(|key| twins.get(&key).cloned().flatten());
                    if twin.is_some() {
                        Remap::Moved
                    } else {
                        Remap::Unmapped
                    }
                }
                Mode::Apply => remap_workspace(repo, workspace, reachable, &twins, deadline),
            };
            match moved {
                Remap::Current => {}
                Remap::Moved => {
                    summary.workspaces_remapped += 1;
                    if settings.mode == Mode::Apply
                        && let Some((twin, _)) = read_bounded(&workspace.checkout())
                            .as_deref()
                            .and_then(checkout_operation)
                    {
                        workspace.operation = twin;
                    }
                }
                Remap::Busy => busy.push(at),
                Remap::Unmapped => unmapped += 1,
            }
        }
        pending = busy;
        if pending.is_empty() {
            break;
        }
        crate::phase_telemetry::add("jj_op_history_remap_busy_retry", Duration::ZERO);
    }
    summary.workspaces_unmapped = unmapped + pending.len() as u64;
}

pub(super) fn remap_workspace(
    repo: &Path,
    workspace: &Workspace,
    reachable: &Protected,
    twins: &Twins,
    deadline: Instant,
) -> Remap {
    // Only real directories: a linked `.jj` or `working_copy` could point
    // the rewrite (or the lock file) at another repository's files.
    let working_copy = Workspace::working_copy(&workspace.root);
    if !real_directory(&workspace.root.join(".jj")) || !real_directory(&working_copy) {
        return Remap::Unmapped;
    }
    let wait = WORKING_COPY_LOCK_WAIT.min(deadline.saturating_duration_since(Instant::now()));
    let lock_path = working_copy.join("working_copy.lock");
    with_working_copy_lock(&lock_path, wait, || {
        let path = workspace.checkout();
        // `read_bounded` refuses a linked `checkout`.
        let Some(bytes) = read_bounded(&path) else {
            return Remap::Unmapped;
        };
        let Some((old, range)) = checkout_operation(&bytes) else {
            return Remap::Unmapped;
        };
        if reachable.operations.contains(&old) {
            return Remap::Current;
        }
        let Some(key) = read_operation(repo, &old).and_then(|operation| operation.twin_key())
        else {
            return Remap::Unmapped;
        };
        let Some(Some(twin)) = twins.get(&key) else {
            return Remap::Unmapped;
        };
        let Some(twin_bytes) = unhex(twin).filter(|twin| twin.len() == range.len()) else {
            return Remap::Unmapped;
        };
        let mut rewritten = bytes.clone();
        rewritten[range].copy_from_slice(&twin_bytes);
        if replace_file(&path, &rewritten).is_err() {
            return Remap::Unmapped;
        }
        Remap::Moved
    })
    .unwrap_or(Remap::Busy)
}
