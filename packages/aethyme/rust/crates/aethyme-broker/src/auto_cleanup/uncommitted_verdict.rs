//! The verdict on uncommitted work, operations and stashes.

use super::*;

/// [`interrupted_removal_deletions`] given the `ls-files -z --stage`
/// listing: `None` whenever the index tracks a submodule (mode `160000`).
pub(crate) fn interrupted_removal_against_index(
    status_z: &str,
    staged_z: &str,
    strict: bool,
) -> Option<usize> {
    let entries = staged_z
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>();
    if entries.iter().any(|entry| entry.starts_with("160000 ")) {
        return None;
    }
    interrupted_removal_deletions(status_z, entries.len(), strict)
}

pub(super) fn uncommitted_verdict(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
    policy: &AutoCleanupPolicy,
    tracked_deletions: TrackedDeletions,
) -> Result<(Option<String>, usize), String> {
    // `--no-optional-locks`: asking must not refresh the index, whose
    // modification time is the worktree activity the idle windows read.
    // `core.fsmonitor=false`: a background judge must not start a monitor
    // daemon for each of hundreds of checkouts; the answer is the same.
    // `core.untrackedCache=false`: a cleanliness proof must not trust a
    // cached untracked listing, as in `unclean_reason`.
    // Timed through the in-progress markers and the stash listing below.
    let _span = crate::phase_telemetry::span("proof_uncommitted_check");
    let args = [
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ];
    // Keeping on any change needs only the first one: the listing stops
    // there. Automatic removal reads the whole list (tracked deletions).
    let status = match tracked_deletions {
        TrackedDeletions::Keep => {
            let strict = policy.strict;
            let mut scan = CountingRecordScan::new(strict);
            match run_proof_git(worktree, &args, &mut |stdout: &[u8]| {
                scan.holds_counting_record(stdout)
            })? {
                ProofListing::Matched(listing) => {
                    return Ok((Some(first_change_reason(&listing, strict)), 0));
                }
                ProofListing::Complete(listing) => listing,
            }
        }
        TrackedDeletions::Automatic { .. } => git(worktree, &args)?,
    };
    let changed = status
        .split('\0')
        .filter(|entry| entry.len() > 3)
        .filter(|entry| {
            // Finder metadata is not somebody's change.
            policy.strict
                || !(entry.starts_with("?? ") && entry[3..].rsplit('/').next() == Some(".DS_Store"))
        })
        .map(|entry| entry[3..].to_string())
        .collect::<Vec<_>>();
    let mut interrupted_removal = 0;
    if let Some(first) = changed.first() {
        let deleted = match tracked_deletions {
            TrackedDeletions::Keep => None,
            TrackedDeletions::Automatic { .. } => {
                interrupted_removal_in(worktree, &status, policy.strict)
            }
        };
        match (tracked_deletions, deleted) {
            (TrackedDeletions::Automatic { marked: true }, Some(deleted)) if !policy.strict => {
                interrupted_removal = deleted;
            }
            (TrackedDeletions::Automatic { marked: true }, Some(deleted)) => {
                return Ok((
                    Some(format!(
                        "{deleted} tracked path(s) deleted by an interrupted removal; strict cleanup removes only pristine checkouts"
                    )),
                    0,
                ));
            }
            (TrackedDeletions::Automatic { marked: false }, Some(deleted)) => {
                return Ok((
                    Some(format!(
                        "{deleted} tracked path(s) deleted with no recorded removal attempt, first: {first}"
                    )),
                    0,
                ));
            }
            _ => {
                return Ok((
                    Some(format!(
                        "{} uncommitted or untracked path(s), first: {first}",
                        changed.len()
                    )),
                    0,
                ));
            }
        }
    }

    Ok((
        in_progress_or_stash_reason(worktree, branch, main_root)?,
        interrupted_removal,
    ))
}

/// A merge, rebase or similar in progress in the checkout, or a stash made
/// on `branch`.
pub(super) fn in_progress_or_stash_reason(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
) -> Result<Option<String>, String> {
    // The checkout's Git directory from its `.git` entry, without a Git
    // child: this runs for every clean candidate of a pass, and the status
    // listing that precedes it just proved the entry resolves. Anything
    // unresolved keeps the checkout, as a failed `rev-parse` did.
    let git_dir = match checkout_git_dir_checked(worktree) {
        Ok(Some(git_dir)) => {
            crate::phase_telemetry::add("proof_git_dir_read_directly", Duration::ZERO);
            git_dir
        }
        Ok(None) => {
            return Err("the checkout's Git directory is missing".to_string());
        }
        Err(error) => {
            return Err(format!("Git directory could not be resolved: {error}"));
        }
    };
    for (marker, what) in [
        ("MERGE_HEAD", "a merge"),
        ("CHERRY_PICK_HEAD", "a cherry-pick"),
        ("REVERT_HEAD", "a revert"),
        ("BISECT_LOG", "a bisect"),
        ("rebase-merge", "a rebase"),
        ("rebase-apply", "a rebase or am"),
    ] {
        if git_dir.join(marker).exists() {
            return Ok(Some(format!("{what} is in progress")));
        }
    }

    if let Some(branch) = branch {
        return stash_made_on_branch(main_root, branch);
    }

    Ok(None)
}

/// A stash made on `branch` (one `git stash list` in `main_root`), as the
/// keep reason proof 3 gives for it.
pub(crate) fn stash_made_on_branch(
    main_root: &Path,
    branch: &str,
) -> Result<Option<String>, String> {
    let stashes = stash_list_memo::stash_listing(main_root, || {
        git(main_root, &["stash", "list", "--format=%gs"])
    })?;
    let made_here = [format!("WIP on {branch}:"), format!("On {branch}:")];
    Ok(stashes
        .lines()
        .find(|line| made_here.iter().any(|prefix| line.starts_with(prefix)))
        .map(|entry| format!("a stash was made on {branch}: {}", entry.trim())))
}
