//! Assembling and rendering the report.

use super::*;

pub(super) fn audit(options: &Options) -> Result<Value, String> {
    let repo = PathBuf::from(
        git(&options.repo, &["rev-parse", "--show-toplevel"])
            .map_err(|_| format!("{} is not inside a git repository", options.repo.display()))?
            .trim(),
    );
    let remote = remote_state(&repo, &options.remote)?;
    let default_tip = remote
        .default_branch
        .as_ref()
        .and_then(|name| remote.heads.get(name))
        .filter(|sha| remote.present.contains(sha))
        .cloned();
    let gh_slug = if options.use_gh {
        github_slug(&repo, &options.remote)
    } else {
        None
    };
    let gh_status = match (options.use_gh, &gh_slug) {
        (false, _) => "disabled (--no-gh)".to_string(),
        (true, None) => "skipped: remote is not a GitHub URL".to_string(),
        (true, Some(slug)) => format!("used for {slug}"),
    };
    let mut context = Context {
        repo: &repo,
        remote: &remote,
        default_tip,
        gh_slug,
        gh_status,
    };

    let worktree_entries = worktrees(&repo)?;
    let mut checked_out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &worktree_entries {
        if let Some(branch) = entry["branch"].as_str() {
            checked_out
                .entry(branch.to_string())
                .or_default()
                .push(entry["path"].as_str().unwrap_or_default().to_string());
        }
    }

    let mut summary: BTreeMap<String, u64> =
        ["on-remote", "contained", "merged-via-pr", "local-only"]
            .into_iter()
            .map(|name| (name.to_string(), 0))
            .collect();
    let mut branches = Vec::new();
    for branch in local_branches(&repo)? {
        let mut entry = classify(&mut context, &branch)?;
        if let Some(name) = entry["classification"].as_str() {
            *summary.entry(name.to_string()).or_default() += 1;
        }
        let mut reasons = Vec::new();
        if remote.default_branch.as_deref() == Some(branch.name.as_str()) {
            reasons.push("default branch".to_string());
        }
        if branch.name == INTEGRATION_BRANCH {
            reasons.push("broker integration branch".to_string());
        }
        for path in checked_out.get(&branch.name).into_iter().flatten() {
            reasons.push(format!("checked out in worktree {path}"));
        }
        entry["name"] = json!(branch.name);
        entry["tip"] = json!(branch.tip);
        entry["committed_at"] = json!(branch.committed_at);
        entry["protected"] = json!(!reasons.is_empty());
        entry["protected_reasons"] = json!(reasons);
        branches.push(entry);
    }

    Ok(json!({
        "repo": repo.display().to_string(),
        "remote": options.remote,
        "remote_source": remote.source,
        "remote_warning": remote.warning,
        "default_branch": remote.default_branch,
        "remote_branch_count": remote.heads.len(),
        "remote_tips_missing_locally": remote.missing_locally,
        "gh": context.gh_status,
        "summary": summary,
        "branches": branches,
        "worktrees": worktree_entries,
    }))
}

pub(super) fn render(report: &Value) -> String {
    let mut out = String::new();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    out.push_str(&format!(
        "Branch audit for {} against {} ({})\n",
        text(&report["repo"]),
        text(&report["remote"]),
        text(&report["remote_source"])
    ));
    if let Some(warning) = report["remote_warning"].as_str() {
        out.push_str(&format!("Warning: {warning}\n"));
    }
    let missing = report["remote_tips_missing_locally"]
        .as_array()
        .map_or(0, Vec::len);
    if missing > 0 {
        out.push_str(&format!(
            "Warning: {missing} remote tip(s) are not in the local repository, so containment in them cannot be proven; `git fetch` may turn local-only verdicts into contained.\n"
        ));
    }
    out.push_str(&format!("GitHub PR lookup: {}\n", text(&report["gh"])));
    let summary = &report["summary"];
    out.push_str(&format!(
        "Summary: {} on-remote, {} contained, {} merged-via-pr, {} local-only\n",
        summary["on-remote"], summary["contained"], summary["merged-via-pr"], summary["local-only"]
    ));

    for class in ["local-only", "merged-via-pr", "contained", "on-remote"] {
        let members: Vec<&Value> = report["branches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|branch| branch["classification"] == class)
            .collect();
        if members.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{class}:\n"));
        for branch in members {
            let protected = branch["protected_reasons"]
                .as_array()
                .filter(|reasons| !reasons.is_empty())
                .map(|reasons| {
                    format!(
                        " [protected: {}]",
                        reasons.iter().map(text).collect::<Vec<_>>().join("; ")
                    )
                })
                .unwrap_or_default();
            let detail = match class {
                "on-remote" => {
                    let names: Vec<String> = branch["evidence"]["remote_branches"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(text)
                        .collect();
                    format!("same tip as {}", names.join(", "))
                }
                "contained" => match branch["evidence"]["contained_in"].as_str() {
                    Some(name) => format!("ancestor of {name}"),
                    None => "reachable from remote tips".to_string(),
                },
                "merged-via-pr" => {
                    let matched: Vec<String> = branch["evidence"]["matched_by"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|item| match item["kind"].as_str() {
                            Some("patch-id") => {
                                format!(
                                    "{} commit(s) patch-equivalent on {}",
                                    item["commits"],
                                    text(&item["on"])
                                )
                            }
                            Some("pr-head-commits") => {
                                format!("{} commit(s) in PR #{} head", item["commits"], item["pr"])
                            }
                            Some("pr-head-tree") => format!("same tree as PR #{} head", item["pr"]),
                            Some("pr-squash-patch") => {
                                format!("same diff as PR #{} squash commit", item["pr"])
                            }
                            _ => item.to_string(),
                        })
                        .collect();
                    matched.join("; ")
                }
                _ => format!(
                    "{} commit(s) match nothing on the remote",
                    branch["uncovered_commit_count"]
                        .as_u64()
                        .or_else(|| branch["unpushed_commit_count"].as_u64())
                        .unwrap_or_default()
                ),
            };
            out.push_str(&format!(
                "  {}  {detail}{protected}\n",
                text(&branch["name"])
            ));
            if class == "local-only" {
                for commit in branch["local_commits"].as_array().into_iter().flatten() {
                    out.push_str(&format!(
                        "      {} {} {}\n",
                        text(&commit["short"]),
                        text(&commit["committed_at"]),
                        text(&commit["subject"])
                    ));
                }
                if let Some(note) = branch["evidence"]["note"].as_str() {
                    out.push_str(&format!("      note: {note}\n"));
                }
            }
        }
    }

    out.push_str("\nWorktrees:\n");
    for worktree in report["worktrees"].as_array().into_iter().flatten() {
        let branch = worktree["branch"]
            .as_str()
            .map_or_else(|| "(detached)".to_string(), str::to_string);
        let mut flags = Vec::new();
        if worktree["broker_managed"] == true {
            flags.push("broker".to_string());
        }
        match worktree["dirty_paths"].as_u64() {
            Some(0) => flags.push("clean".to_string()),
            Some(count) => flags.push(format!("{count} dirty path(s)")),
            None if worktree["exists"] == false => flags.push("missing".to_string()),
            None => {}
        }
        if let Some(reason) = worktree["prunable"].as_str() {
            flags.push(format!("prunable: {reason}"));
        }
        if worktree["locked"] == true {
            flags.push("locked".to_string());
        }
        out.push_str(&format!(
            "  {}  {branch}  [{}]\n",
            text(&worktree["path"]),
            flags.join(", ")
        ));
    }
    out.push_str("\nRead-only report: nothing was fetched or deleted.\n");
    out
}
