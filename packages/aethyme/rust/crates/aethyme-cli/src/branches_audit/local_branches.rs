//! Local branches and their unpushed commits.

use super::*;

pub(super) fn local_branches(repo: &Path) -> Result<Vec<LocalBranch>, String> {
    let listing = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)%00%(objectname)%00%(committerdate:iso-strict)",
            "refs/heads",
        ],
    )?;
    Ok(listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\0');
            Some(LocalBranch {
                name: fields.next()?.to_string(),
                tip: fields.next()?.to_string(),
                committed_at: fields.next().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

/// Commits reachable from `tip` and from no locally present remote tip.
pub(super) fn unpushed_commits(
    repo: &Path,
    tip: &str,
    remote: &RemoteState,
) -> Result<Vec<String>, String> {
    let mut args = vec!["rev-list", tip];
    if !remote.present.is_empty() {
        args.push("--not");
        args.extend(remote.present.iter().map(String::as_str));
    }
    Ok(git(repo, &args)?.lines().map(str::to_string).collect())
}

/// Commits of `tip` with an equivalent patch reachable from `upstream`.
/// The broker's verbatim comparison, not `git cherry`, whose patch ids ignore
/// whitespace: a whitespace-only difference is not an equivalent patch. Any
/// failure reports no equivalents, so nothing is called landed by mistake.
pub(super) fn patch_equivalent(repo: &Path, upstream: &str, tip: &str) -> BTreeSet<String> {
    aethyme_broker::GitRepo::discover(repo)
        .and_then(|git| git.cherry_marked(upstream, tip, aethyme_broker::CherrySide::Right))
        .map(|marked| {
            marked
                .into_iter()
                .filter_map(|(commit, equivalent)| equivalent.then_some(commit))
                .collect()
        })
        .unwrap_or_default()
}
