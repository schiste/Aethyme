//! Exact sub-issue and dependency requests.

use super::*;

/// Only exact, issue-only sub-issue requests can use the issue relationship
/// lock. The repository-specific guard still verifies the target before execution.
pub(crate) fn is_sub_issue_write(args: &[String]) -> bool {
    let [api, flag, method, endpoint, field_flag, field] = args else {
        return false;
    };
    if api != "api" || flag != "-X" || field_flag != "-F" {
        return false;
    }
    let parts: Vec<&str> = endpoint.split('/').collect();
    let ["repos", owner, repo, "issues", _, resource] = parts.as_slice() else {
        return false;
    };
    if owner.is_empty()
        || repo.is_empty()
        || !matches!(
            (method.as_str(), *resource),
            ("POST", "sub_issues") | ("DELETE", "sub_issue")
        )
    {
        return false;
    }
    is_safe_write(
        &[flag, method, endpoint, field_flag, field],
        &format!("{owner}/{repo}"),
    )
}

pub(crate) fn is_sub_issue_removal(args: &[String]) -> bool {
    is_sub_issue_write(args) && args.get(2).is_some_and(|method| method == "DELETE")
}

/// Exact native dependency requests can share the issue-only lock; all other
/// forms remain subject to the general reference-write guard.
pub(crate) fn is_issue_dependency_write(args: &[String]) -> bool {
    let (method, endpoint, tokens): (&str, &str, Vec<&str>) = match args {
        [api, flag, method, endpoint, field_flag, field]
            if api == "api" && flag == "-X" && method == "POST" && field_flag == "-F" =>
        {
            (
                method,
                endpoint,
                vec![flag, method, endpoint, field_flag, field],
            )
        }
        [api, flag, method, endpoint] if api == "api" && flag == "-X" && method == "DELETE" => {
            (method, endpoint, vec![flag, method, endpoint])
        }
        _ => return false,
    };
    let parts: Vec<&str> = endpoint.split('/').collect();
    let (owner, repo, issue) = match parts.as_slice() {
        [
            "repos",
            owner,
            repo,
            "issues",
            issue,
            "dependencies",
            "blocked_by",
        ] if method == "POST" => (*owner, *repo, *issue),
        [
            "repos",
            owner,
            repo,
            "issues",
            issue,
            "dependencies",
            "blocked_by",
            _,
        ] if method == "DELETE" => (*owner, *repo, *issue),
        _ => return false,
    };
    if !is_plain_label(owner)
        || !is_plain_label(repo)
        || matches!(owner, "." | "..")
        || matches!(repo, "." | "..")
        || issue.parse::<u64>().ok().is_none_or(|id| id == 0)
    {
        return false;
    }
    is_safe_write(&tokens, &format!("{owner}/{repo}"))
}
