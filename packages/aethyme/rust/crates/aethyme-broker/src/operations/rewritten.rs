//! Rewritten branches and directories.

use super::*;

/// The subset of git_destructive_branch_targets a git command deletes or
/// moves non-fast-forward. A plain push is a fast-forward the remote enforces;
/// the parsed push plan distinguishes it from deletions and forced updates.
pub(super) fn git_rewritten_branches(argv: &[String]) -> Vec<String> {
    if let Some(args) = git_subcommand_args(argv)
        && let Some((command, _)) = args.split_first()
        && matches!(command.as_str(), "push" | "send-pack")
    {
        return git_push_branch_targets(argv)
            .ok()
            .flatten()
            .map_or_else(Vec::new, |targets| targets.rewrite);
    }
    git_destructive_branch_targets(argv)
}

pub(super) fn same_directory(left: &Path, right: &Path) -> bool {
    matches!(
        (left.canonicalize(), right.canonicalize()),
        (Ok(left), Ok(right)) if left == right
    )
}
