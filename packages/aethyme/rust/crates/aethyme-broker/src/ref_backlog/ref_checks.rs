//! Whether a tracking ref may be deleted.

use super::*;

/// The remote-tracking rule for one ref, as a pure function.
pub(crate) fn judge_tracking_ref(
    reference: &TrackingRef,
    default_branch: &str,
    remote_branches: &BTreeSet<String>,
) -> Verdict {
    let branch = reference.name.as_str();
    if reference.symbolic || branch == "HEAD" {
        return Verdict::Keep("symbolic_ref");
    }
    if branch == default_branch {
        return Verdict::Keep("default_branch");
    }
    if remote_branches.contains(branch) {
        return Verdict::Keep("present_on_remote");
    }
    Verdict::Remove
}

pub(super) fn unsafe_remote_name(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('-')
        || name.starts_with('+')
        || name
            .chars()
            .any(|c| matches!(c, ':' | '*' | '/' | '\\') || c.is_whitespace() || c.is_control())
}

/// Whether `oid` names a commit in this repository.
pub(super) fn commit_exists(root: &std::path::Path, oid: &str, budget: Duration) -> bool {
    oid.len() >= 40
        && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        && run_git(
            root,
            &["cat-file", "-e", &format!("{oid}^{{commit}}")],
            None,
            budget,
        )
        .is_ok()
}

/// The tips of `refs` that some commit of is reachable from no local branch,
/// tag, `refs/aethyme/*` ref or `keep_ref`: one `git rev-list --stdin --not
/// ...`, whose output holds every commit those tips reach that nothing else
/// does. Any failure (including the deadline) is an error, so the caller
/// prunes nothing.
pub(super) fn uncontained_tips(
    root: &std::path::Path,
    refs: &[&TrackingRef],
    keep_ref: &str,
    budget: Duration,
) -> Result<BTreeSet<String>, String> {
    let mut input = String::new();
    for reference in refs {
        input.push_str(&reference.object_id);
        input.push('\n');
    }
    let output = run_git(
        root,
        &[
            "rev-list",
            "--stdin",
            "--not",
            "--branches",
            "--tags",
            "--glob=refs/aethyme/*",
            keep_ref,
        ],
        Some(input.as_bytes()),
        budget,
    )?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "rev-list output was not UTF-8".to_string())?;
    Ok(text.lines().map(str::to_string).collect())
}
