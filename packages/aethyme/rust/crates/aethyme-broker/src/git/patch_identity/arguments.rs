//! The pinned diff formats of patch ids.

use super::*;

/// Errors from git operations. `Git` carries the failing subcommand and
/// stderr so callers can surface actionable messages verbatim.
/// How every patch identity is computed. `--verbatim` keeps whitespace:
/// `--stable` (and Git's internal `--cherry-mark`/`git cherry` ids) strip it,
/// so a commit whose only change is whitespace -- a re-indented Python block,
/// tabs turned into spaces in a Makefile -- would count as already landed and
/// its worktree as safe to remove. Every caller is a safety verdict (landed,
/// unpushed, cleanup-safe, reconcile containment), and a re-indented port
/// reported as not landed is merely kept.
pub(in super::super) const PATCH_ID_ARGS: [&str; 2] = ["patch-id", "--verbatim"];

/// Diff formatting shared by recovery patches and patch-ID producers.
pub(in super::super) const PINNED_DIFF_FORMAT_ARGS: [&str; 5] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Additional options that make every patch-ID producer compare the same
/// complete, deterministic change set.
const PATCH_ID_DIFF_ARGS: [&str; 6] = [
    "--full-index",
    "--ignore-submodules=none",
    "--no-renames",
    "--diff-algorithm=myers",
    "--no-indent-heuristic",
    "--unified=3",
];

pub(in super::super) fn patch_id_diff_args() -> Vec<&'static str> {
    let mut args = PINNED_DIFF_FORMAT_ARGS.to_vec();
    args.extend(PATCH_ID_DIFF_ARGS);
    args
}

pub(in super::super) fn first_parent_patch_id_log_args() -> Vec<&'static str> {
    let mut args = vec!["log", "--no-walk=unsorted", "--stdin", "-p"];
    args.extend(patch_id_diff_args());
    args.extend(["--diff-merges=first-parent", "--format=commit %H"]);
    args
}
