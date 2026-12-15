//! Moving idle workspaces forward to the head before an abandon.
//!
//! The cut must stay below every workspace's operation, so one checkout
//! left idle for days pins the whole history. A workspace whose
//! working-copy commit is the same in its recorded operation's view and in
//! the head's view is not stale: JJ itself records the newer operation the
//! next time a command that snapshots runs there (any command without
//! `--ignore-working-copy` or `--at-op`), rewriting only the `checkout` file
//! and no working-copy file. Doing that
//! write ahead of time (under the working copy's own lock, only when the
//! checkout still names the operation read before, and only for a checkout
//! idle for [`ADVANCE_IDLE_AFTER`]) frees the history below it. A workspace
//! whose commit differs is stale and keeps its operation: `jj workspace
//! update-stale` needs it.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::{
    MAX_VIEW_BYTES, Mode, Protected, Settings, TrimSummary, WORKING_COPY_LOCK_WAIT, Workspace,
    checkout_operation, is_root, length_delimited, read_bounded, read_bounded_by, read_operation,
    real_directory, regular_file, replace_file, store, unhex, with_working_copy_lock,
};

/// A checkout unchanged for this long may be moved forward. Younger ones
/// sit near the head (well within `keep`) and may belong to an agent at
/// work.
pub(crate) const ADVANCE_IDLE_AFTER: Duration = Duration::from_secs(3600);
/// All advances of one pass together.
const ADVANCE_BUDGET: Duration = Duration::from_secs(20);

/// The working-copy commit of each workspace a view names: its
/// working-copy map (field 8, entries {1: name, 2: commit id}).
pub(crate) fn view_working_copies(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    let mut copies = BTreeMap::new();
    for (field, range) in length_delimited(bytes)? {
        if field != 8 {
            continue;
        }
        let entry = &bytes[range];
        let (mut name, mut commit) = (None, None);
        for (key, range) in length_delimited(entry)? {
            match key {
                1 => name = Some(std::str::from_utf8(&entry[range]).ok()?.to_string()),
                2 => commit = Some(entry[range].to_vec()),
                _ => {}
            }
        }
        copies.insert(name?, commit?);
    }
    Some(copies)
}

/// The working copies of `operation`'s view; `None` when anything is
/// unreadable.
fn working_copies_at(repo: &Path, operation: &str) -> Option<BTreeMap<String, Vec<u8>>> {
    let view = read_operation(repo, operation)?.view?;
    let bytes = read_bounded_by(&store(repo).join("views").join(view), MAX_VIEW_BYTES)?;
    view_working_copies(&bytes)
}

/// Move every idle, non-stale workspace at a reachable operation other than
/// the single head to that head (dry: count them). Only called when an
/// abandon is about to be attempted.
pub(super) fn advance_all(
    repo: &Path,
    workspaces: &mut [Workspace],
    reachable: &Protected,
    settings: &Settings,
    now: SystemTime,
    summary: &mut TrimSummary,
) {
    summary.workspaces_advanced = 0;
    let mut heads = reachable.heads.iter();
    let (Some(head), None) = (heads.next(), heads.next()) else {
        return;
    };
    if is_root(head) {
        return;
    }
    let _span = crate::phase_telemetry::span("jj_op_history_advance");
    let Some(at_head) = working_copies_at(repo, head) else {
        return;
    };
    let mut views: HashMap<String, Option<BTreeMap<String, Vec<u8>>>> = HashMap::new();
    let deadline = Instant::now() + ADVANCE_BUDGET;
    for workspace in workspaces.iter_mut() {
        if settings.mode == Mode::Apply && Instant::now() >= deadline {
            break;
        }
        if &workspace.operation == head || !reachable.operations.contains(&workspace.operation) {
            continue;
        }
        let idle = regular_file(&workspace.checkout())
            .and_then(|metadata| metadata.modified().ok())
            .is_some_and(|modified| {
                now.duration_since(modified)
                    .is_ok_and(|age| age >= settings.advance_idle_after)
            });
        if !idle {
            continue;
        }
        let at_operation = views
            .entry(workspace.operation.clone())
            .or_insert_with(|| working_copies_at(repo, &workspace.operation));
        let same_commit = match (
            at_operation
                .as_ref()
                .and_then(|copies| copies.get(&workspace.name)),
            at_head.get(&workspace.name),
        ) {
            (Some(before), Some(after)) => before == after,
            _ => false,
        };
        if !same_commit {
            continue;
        }
        let advanced = match settings.mode {
            Mode::DryRun => true,
            Mode::Apply => advance_workspace(workspace, head, deadline),
        };
        if advanced {
            workspace.operation = head.clone();
            summary.workspaces_advanced += 1;
        }
    }
}

/// Rewrite `workspace`'s recorded operation to `head` under its working
/// copy's lock, only when it still names the operation read before. False
/// when busy, changed, linked or unwritable: the workspace keeps its pin.
fn advance_workspace(workspace: &Workspace, head: &str, deadline: Instant) -> bool {
    let working_copy = Workspace::working_copy(&workspace.root);
    if !real_directory(&workspace.root.join(".jj")) || !real_directory(&working_copy) {
        return false;
    }
    let wait = WORKING_COPY_LOCK_WAIT.min(deadline.saturating_duration_since(Instant::now()));
    if wait.is_zero() {
        return false;
    }
    with_working_copy_lock(&working_copy.join("working_copy.lock"), wait, || {
        let path = workspace.checkout();
        let Some(bytes) = read_bounded(&path) else {
            return false;
        };
        let Some((recorded, range)) = checkout_operation(&bytes) else {
            return false;
        };
        if recorded != workspace.operation {
            return false;
        }
        let Some(head_bytes) = unhex(head).filter(|head| head.len() == range.len()) else {
            return false;
        };
        let mut rewritten = bytes.clone();
        rewritten[range].copy_from_slice(&head_bytes);
        replace_file(&path, &rewritten).is_ok()
    })
    .unwrap_or(false)
}
