//! Resource scopes of a command.

use super::*;

/// `gh` flags that consume the following argument, so a positional scan does
/// not mistake a flag's value for the command's own operand.
pub(super) const GH_VALUE_FLAGS: &[&str] = &[
    "-X",
    "--method",
    "-f",
    "--raw-field",
    "-F",
    "--field",
    "-H",
    "--header",
    "-q",
    "--jq",
    "-t",
    "--template",
    "--input",
    "--hostname",
    "--cache",
    "-b",
    "--body",
    "--body-file",
    "-R",
    "--repo",
    "--title",
];

/// First operand that is not a flag or a flag's value.
///
/// `--flag=value` is skipped by the leading-dash test; a bare `--flag value`
/// pair is skipped by `GH_VALUE_FLAGS`. Anything unrecognized falls through to
/// the caller, which treats a parse it cannot explain as repository-wide.
pub(super) fn first_positional(args: &[String]) -> Option<&str> {
    let mut skip_value = false;
    for arg in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if GH_VALUE_FLAGS.contains(&arg.as_str()) {
            skip_value = true;
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        return Some(arg.as_str());
    }
    None
}

/// Per-resource coordination scope for a provider write that provably mutates
/// no Git ref and no repository setting.
///
/// `None` means repository-wide, and is the conservative default: every
/// command not on this closed list keeps the historical lock, as does any
/// spelling this cannot parse with certainty. Widening the list is a decision
/// about what "touches no ref" means; narrowing it is always safe.
///
/// Derived from the command line alone. That is the property that makes it
/// usable: the scope must be known *before* the operation queues, so resolving
/// it cannot involve a provider round-trip (#181). A comment or review write
/// has no affected ref, and the resource it does touch is already an operand.
pub(super) fn resource_lock_scope(provider: OperationProvider, args: &[String]) -> Option<String> {
    if provider == OperationProvider::Git {
        return git_scopes::resource_scope(args);
    }
    // Serialize all sub-issue changes together: a child can only have one
    // parent, including when different parent issue numbers are involved.
    if crate::gh_ref_guard::is_issue_dependency_write(args) {
        return Some("issues/dependencies".into());
    }
    if crate::gh_ref_guard::is_sub_issue_write(args) {
        return Some("issues/sub-issues".into());
    }
    // `pr edit <n>` and `pr ready <n>` change one pull request's own fields
    // and draft state and no Git ref. Only the selector in the first operand
    // position qualifies: there it cannot be the value of an earlier flag.
    if let [pr, action, number, ..] = args
        && pr == "pr"
        && matches!(action.as_str(), "edit" | "ready")
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(number) = number.parse::<u64>()
        // A base change moves the pull request to another target branch and
        // invalidates the open-PR listing; it keeps the repository lane.
        && !(action == "edit" && push_and_coordinated::gh_pr_edit_changes_base(args))
    {
        return Some(format!("pull/{number}"));
    }
    match args.first()?.as_str() {
        command @ ("pr" | "issue") => {
            let resource = match (command, args.get(1)?.as_str()) {
                (_, "comment") => "comments",
                ("pr", "review") => "reviews",
                _ => return None,
            };
            let collection = if command == "pr" { "pull" } else { "issue" };
            // A selector that is not a plain number may be a URL or a branch,
            // which this cannot resolve without asking the provider.
            let number: u64 = first_positional(args.get(2..)?)?.parse().ok()?;
            Some(format!("{collection}/{number}/{resource}"))
        }
        "api" => api_resource_scope(args),
        _ => None,
    }
}

/// Resource scope for the `gh api` spelling of a comment or review write.
///
/// Only exact six-segment REST collection endpoints and the two allowlisted
/// single-thread GraphQL mutations qualify. Other paths and GraphQL queries
/// remain repository-scoped.
fn api_resource_scope(args: &[String]) -> Option<String> {
    let path = first_positional(args.get(1..)?)?;
    // A query string addresses the same resource; anything after `?` only
    // filters or paginates it.
    let path = path.split('?').next()?.trim_matches('/');
    if path == "graphql" {
        return crate::gh_ref_guard::review_thread_resource_scope(args);
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != 6 || segments[0] != "repos" {
        return None;
    }
    let number: u64 = segments[4].parse().ok()?;
    match (segments[3], segments[5]) {
        ("pulls", "reviews") => Some(format!("pull/{number}/reviews")),
        ("pulls", "comments") => Some(format!("pull/{number}/comments")),
        ("issues", "comments") => Some(format!("issue/{number}/comments")),
        _ => None,
    }
}
