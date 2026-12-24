//! Branches a push destroys or names.

use super::*;

/// A push destination without a namespace is a branch. Full branch refs are
/// also branches; tags and other refs (including refs/remotes/*) are not.
/// Git completes `heads/<branch>` to the full ref, so it names that branch.
pub(super) fn push_branch_name(reference: &str) -> Result<Option<String>, String> {
    if let Some(branch) = reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("heads/"))
    {
        if branch.is_empty() || branch.ends_with('/') || branch.contains("//") {
            return Err(format!("invalid branch destination {reference:?}"));
        }
        return Ok(Some(branch.to_string()));
    }
    if reference.starts_with("refs/") {
        return Ok(None);
    }
    Ok(Some(reference.to_string()))
}

pub(super) fn git_destructive_branch_targets(args: &[String]) -> Vec<String> {
    let Some(subcommand_args) = git_subcommand_args(args) else {
        return Vec::new();
    };
    let Some((command, rest)) = subcommand_args.split_first() else {
        return Vec::new();
    };
    if matches!(command.as_str(), "push" | "send-pack") {
        return git_push_branch_targets(args)
            .ok()
            .flatten()
            .map_or_else(Vec::new, |targets| targets.all());
    }
    let positionals = git_positionals(rest);
    let references: Vec<&str> = match command.as_str() {
        "branch" if has_any(rest, &["-r", "--remotes"]) || has_short_flag(rest, 'r') => {
            // branch -dr origin/<branch> names the remote-tracking ref.
            positionals
                .iter()
                .map(|name| name.split_once('/').map_or(*name, |(_, branch)| branch))
                .collect()
        }
        "branch" | "update-ref" => positionals,
        _ => Vec::new(),
    };
    branch_names(references)
}

/// Strip refs/heads/ and refs/remotes/<remote>/ to the branch name.
fn branch_names(references: Vec<&str>) -> Vec<String> {
    references
        .into_iter()
        .map(|reference| {
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                branch
            } else if let Some(rest) = reference.strip_prefix("refs/remotes/") {
                rest.split_once('/').map_or(rest, |(_, branch)| branch)
            } else {
                reference
            }
        })
        .filter(|branch| !branch.is_empty())
        .map(str::to_string)
        .collect()
}
