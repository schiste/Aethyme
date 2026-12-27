//! Patch ids, presence and description of commits.

use super::*;

/// Verbatim patch id of the change `from..to`, or `None` for an empty change.
/// `--verbatim` keeps whitespace, so a whitespace-only difference is never
/// read as the same patch (and the branch never as safe to delete).
pub(super) fn patch_id(repo: &Path, from: &str, to: &str) -> Option<String> {
    // Plumbing `diff-tree`, not porcelain `diff`: wrappers that rewrite
    // `git diff` output must not change the patch being identified.
    let patch = git(repo, &["diff-tree", "-p", "--no-color", from, to]).ok()?;
    if patch.trim().is_empty() {
        return None;
    }
    let ids = git_with_input(repo, &["patch-id", "--verbatim"], patch.as_bytes()).ok()?;
    ids.split_whitespace().next().map(str::to_string)
}

pub(super) fn commit_present(repo: &Path, sha: &str) -> bool {
    git_succeeds(repo, &["cat-file", "-e", &format!("{sha}^{{commit}}")])
}

pub(super) fn describe_commit(repo: &Path, sha: &str) -> Value {
    let line = git(repo, &["show", "-s", "--format=%h%x00%cI%x00%s", sha]).unwrap_or_default();
    let mut fields = line.trim_end().splitn(3, '\0');
    json!({
        "sha": sha,
        "short": fields.next().unwrap_or_default(),
        "committed_at": fields.next().unwrap_or_default(),
        "subject": fields.next().unwrap_or_default(),
    })
}
