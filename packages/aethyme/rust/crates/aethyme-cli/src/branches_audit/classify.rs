//! The verdict for one branch.

use super::*;

pub(super) fn classify(context: &mut Context<'_>, branch: &LocalBranch) -> Result<Value, String> {
    let repo = context.repo;
    let remote = context.remote;
    let matching: Vec<&String> = remote
        .heads
        .iter()
        .filter(|(_, sha)| **sha == branch.tip)
        .map(|(name, _)| name)
        .collect();
    if !matching.is_empty() {
        return Ok(json!({
            "classification": "on-remote",
            "evidence": { "remote_branches": matching },
        }));
    }

    let unpushed = unpushed_commits(repo, &branch.tip, remote)?;
    if unpushed.is_empty() {
        // Name one remote branch that contains the tip, default branch first.
        let mut candidates: Vec<(&String, &String)> = remote.heads.iter().collect();
        candidates.sort_by_key(|(name, _)| {
            Some(name.as_str()) != context.remote.default_branch.as_deref()
        });
        let container = candidates.into_iter().find(|(_, sha)| {
            remote.present.contains(sha)
                && git_succeeds(repo, &["merge-base", "--is-ancestor", &branch.tip, sha])
        });
        return Ok(json!({
            "classification": "contained",
            "evidence": { "contained_in": container.map(|(name, _)| name) },
        }));
    }
    if unpushed.len() > MAX_COMPARED_COMMITS {
        return Ok(json!({
            "classification": "local-only",
            "unpushed_commit_count": unpushed.len(),
            "local_commits": unpushed.iter().take(MAX_LISTED_COMMITS).map(|sha| describe_commit(repo, sha)).collect::<Vec<_>>(),
            "evidence": { "note": format!("more than {MAX_COMPARED_COMMITS} unpushed commits; not compared patch by patch") },
        }));
    }

    let mut uncovered: BTreeSet<String> = unpushed.iter().cloned().collect();
    let mut matched: Vec<Value> = Vec::new();
    if let (Some(default_branch), Some(default_tip)) = (
        context.remote.default_branch.as_deref(),
        context.default_tip.as_deref(),
    ) {
        let equivalent = patch_equivalent(repo, default_tip, &branch.tip);
        let hits: Vec<String> = uncovered.intersection(&equivalent).cloned().collect();
        if !hits.is_empty() {
            matched
                .push(json!({ "kind": "patch-id", "on": default_branch, "commits": hits.len() }));
            uncovered.retain(|sha| !equivalent.contains(sha));
        }
    }

    let mut pull_requests: Vec<Value> = Vec::new();
    if !uncovered.is_empty()
        && let Some(slug) = context.gh_slug.clone()
    {
        match merged_prs(&slug, &branch.name) {
            Ok(prs) => {
                for pr in prs {
                    let head_present = commit_present(repo, &pr.head);
                    pull_requests.push(json!({
                        "number": pr.number,
                        "url": pr.url,
                        "merged_at": pr.merged_at,
                        "head": pr.head,
                        "head_present_locally": head_present,
                    }));
                    if uncovered.is_empty() {
                        continue;
                    }
                    if head_present {
                        if git(repo, &["rev-parse", &format!("{}^{{tree}}", branch.tip)]).ok()
                            == git(repo, &["rev-parse", &format!("{}^{{tree}}", pr.head)]).ok()
                        {
                            matched.push(json!({ "kind": "pr-head-tree", "pr": pr.number }));
                            uncovered.clear();
                            continue;
                        }
                        let in_head: BTreeSet<String> = uncovered
                            .iter()
                            .filter(|sha| {
                                git_succeeds(repo, &["merge-base", "--is-ancestor", sha, &pr.head])
                            })
                            .cloned()
                            .collect();
                        let equivalent = patch_equivalent(repo, &pr.head, &branch.tip);
                        let before = uncovered.len();
                        uncovered.retain(|sha| !in_head.contains(sha) && !equivalent.contains(sha));
                        if uncovered.len() < before {
                            matched.push(json!({
                                "kind": "pr-head-commits",
                                "pr": pr.number,
                                "commits": before - uncovered.len(),
                            }));
                        }
                    }
                    if !uncovered.is_empty()
                        && let Some(merge_commit) = pr.merge_commit.as_deref()
                        && commit_present(repo, merge_commit)
                        && let Some(default_tip) = context.default_tip.as_deref()
                        && let Ok(base) = git(repo, &["merge-base", default_tip, &branch.tip])
                    {
                        // A squash merge folds the branch into one commit:
                        // compare the branch's whole diff with that commit's.
                        let branch_patch = patch_id(repo, base.trim(), &branch.tip);
                        let squash_patch =
                            patch_id(repo, &format!("{merge_commit}^"), merge_commit);
                        if branch_patch.is_some() && branch_patch == squash_patch {
                            matched.push(json!({ "kind": "pr-squash-patch", "pr": pr.number }));
                            uncovered.clear();
                        }
                    }
                }
            }
            Err(error) => {
                context.gh_status = format!("unavailable: {error}");
                context.gh_slug = None;
            }
        }
    }

    if uncovered.is_empty() {
        return Ok(json!({
            "classification": "merged-via-pr",
            "unpushed_commit_count": unpushed.len(),
            "evidence": { "matched_by": matched, "pull_requests": pull_requests },
        }));
    }
    // Keep rev-list order (newest first) for the listing.
    let remaining: Vec<&String> = unpushed
        .iter()
        .filter(|sha| uncovered.contains(*sha))
        .collect();
    let mut evidence = json!({ "matched_by": matched, "pull_requests": pull_requests });
    if !pull_requests.is_empty() {
        evidence["note"] = json!(
            "a merged PR exists for this branch name, but these commits match nothing it merged; \
             they may be drafts the PR superseded. Read them before deleting the branch."
        );
    }
    Ok(json!({
        "classification": "local-only",
        "unpushed_commit_count": unpushed.len(),
        "uncovered_commit_count": remaining.len(),
        "local_commits": remaining.iter().take(MAX_LISTED_COMMITS).map(|sha| describe_commit(repo, sha)).collect::<Vec<_>>(),
        "evidence": evidence,
    }))
}
