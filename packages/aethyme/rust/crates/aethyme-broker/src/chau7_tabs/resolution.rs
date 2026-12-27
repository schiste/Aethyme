//! Resolving which tab runs a session's worktree.

use super::*;

/// Resolve the tab running `worktree_path` on `branch`.
///
/// Worktree identity carries the decision. Broker worktrees are unique per
/// session, whereas a branch is not: several agents routinely share one branch
/// across separate checkouts, so branch-first matching would deliver to an
/// arbitrary sibling. Branch is checked afterwards, as a staleness guard --
/// a tab that has moved on is no longer the right recipient.
pub fn resolve_session_tab(
    tabs: &[Chau7Tab],
    worktree_path: &str,
    branch: &str,
) -> Result<Chau7Resolution, Chau7ResolutionRefusal> {
    let wanted = normalize_path(worktree_path);
    let matches: Vec<&Chau7Tab> = tabs
        .iter()
        .filter(|tab| {
            tab.cwd
                .as_deref()
                .map(|cwd| normalize_path(cwd) == wanted)
                .unwrap_or(false)
        })
        .collect();

    let tab = match matches.as_slice() {
        [] => {
            return Err(Chau7ResolutionRefusal::NoTabForWorktree {
                worktree: worktree_path.to_string(),
            });
        }
        [single] => *single,
        several => {
            return Err(Chau7ResolutionRefusal::AmbiguousWorktree {
                worktree: worktree_path.to_string(),
                candidates: several.iter().map(|tab| tab.tab_id.clone()).collect(),
            });
        }
    };

    // Only a *known, different* branch is evidence of staleness. Chau7 reports
    // no branch at all for broker worktrees -- verified live: an ordinary
    // checkout comes back with `git_branch: "main"`, a worktree under the host
    // state directory comes back null. Treating absence as divergence would
    // refuse every delivery to exactly the sessions this feature exists for.
    // Worktree identity has already picked the session out uniquely; the branch
    // check narrows an already-unique match, so it must not veto on silence.
    if let Some(observed) = tab.git_branch.as_deref()
        && observed != branch
    {
        return Err(Chau7ResolutionRefusal::BranchDiverged {
            tab_id: tab.tab_id.clone(),
            expected_branch: branch.to_string(),
            observed_branch: Some(observed.to_string()),
        });
    }

    Ok(Chau7Resolution {
        tab_id: tab.tab_id.clone(),
        readiness: Chau7TabReadiness::from_status(tab.status.as_deref()),
        mcp_controlled: tab.is_mcp_controlled.unwrap_or(false),
    })
}

/// Tabs whose working directory is `workspace`.
///
/// The provisioning counterpart to [`resolve_session_tab`]: before a new tab is
/// spawned for a job, whether one is already doing that job is a question about
/// the directory it would run in. Exposed separately so path comparison stays
/// in this module -- it decides who receives someone else's review, and a
/// second spelling of it elsewhere would eventually disagree with this one.
///
/// No branch check, deliberately. Divergence means a session's tab has moved on
/// and is the wrong recipient; here the same fact means a tab is still occupying
/// the directory, which is exactly the reason not to spawn another.
pub fn workspace_tab_ids(tabs: &[Chau7Tab], workspace: &str) -> Vec<String> {
    let wanted = normalize_path(workspace);
    tabs.iter()
        .filter(|tab| {
            tab.cwd
                .as_deref()
                .map(|cwd| normalize_path(cwd) == wanted)
                .unwrap_or(false)
        })
        .map(|tab| tab.tab_id.clone())
        .collect()
}

/// Trailing separators only. Anything cleverer -- symlink resolution, case
/// folding -- would compare paths the filesystem may not agree are the same,
/// and this comparison decides who receives someone else's review.
fn normalize_path(path: &str) -> &str {
    path.trim_end_matches('/')
}
