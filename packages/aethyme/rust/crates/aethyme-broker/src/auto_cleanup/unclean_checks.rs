//! Why a checkout is not clean.

use super::*;

/// The keep reason of a listing ended at its first change.
pub(super) fn first_change_reason(listing: &str, strict: bool) -> String {
    format!(
        "at least 1 uncommitted or untracked path(s), first: {}",
        first_counting_record(listing, strict).unwrap_or_default()
    )
}

/// Proof 3: nothing in the checkout is somebody's unrecorded work.
///
/// `Ok(None)` is clean; `Ok(Some(reason))` names what keeps it; `Err` is a
/// listing that failed, which the caller also treats as keep. One
/// `git status --ignored=matching` pass answers both the uncommitted and the
/// ignored question, so a clean checkout is walked once; it stops at the
/// first change, so a dirty one answers as soon as Git prints it.
pub(crate) fn unclean_reason(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
    policy: &AutoCleanupPolicy,
) -> Result<Option<String>, String> {
    unclean_reason_with(
        worktree,
        branch,
        main_root,
        policy,
        UnknownIgnoredDirectories::Keep,
    )
}

/// How proof 3 treats an ignored directory nothing catalogues as
/// regenerable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnknownIgnoredDirectories {
    /// It keeps the checkout, whatever it holds.
    Keep,
    /// It keeps the checkout unless its whole subtree holds no file, link
    /// or special node ([`ignored_directory_holds_no_files`]).
    ReleaseWhenEmpty,
}

fn unclean_reason_with(
    worktree: &Path,
    branch: Option<&str>,
    main_root: &Path,
    policy: &AutoCleanupPolicy,
    unknown_directories: UnknownIgnoredDirectories,
) -> Result<Option<String>, String> {
    let _span = crate::phase_telemetry::span("proof_unclean_check");
    let strict = policy.strict;
    let listing = match run_proof_git(
        worktree,
        &[
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--ignore-submodules=none",
        ],
        &mut {
            let mut scan = CountingRecordScan::new(strict);
            move |stdout: &[u8]| scan.holds_counting_record(stdout)
        },
    )? {
        ProofListing::Matched(listing) => return Ok(Some(first_change_reason(&listing, strict))),
        ProofListing::Complete(listing) => listing,
    };
    let records = status_records(&listing);
    let changed = records
        .iter()
        .filter(|(code, path)| status_record_counts(code, path, strict))
        .collect::<Vec<_>>();
    if let Some((_, first)) = changed.first() {
        return Ok(Some(format!(
            "{} uncommitted or untracked path(s), first: {first}",
            changed.len()
        )));
    }
    if let Some(reason) = in_progress_or_stash_reason(worktree, branch, main_root)? {
        return Ok(Some(reason));
    }
    ignored_reason_from_status(worktree, &records, policy, unknown_directories)
}
