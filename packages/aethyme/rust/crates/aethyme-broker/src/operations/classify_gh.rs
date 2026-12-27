//! Classifying a gh command.

use super::*;

/// The HTTP method `gh api` will use. gh's flag parser keeps the LAST of
/// `-X GET … -X DELETE`, so this must too: taking the first would classify a
/// branch deletion as a read (#393).
fn gh_method(args: &[String]) -> Option<&str> {
    let mut method = None;
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        if matches!(arg.as_str(), "-X" | "--method") {
            method = iter.peek().map(|value| value.as_str());
        } else if let Some(value) = arg.strip_prefix("--method=") {
            method = Some(value);
        } else if let Some(value) = arg.strip_prefix("-X").filter(|value| !value.is_empty()) {
            // `-XDELETE`: the method bundled into the flag, as curl also accepts.
            method = Some(value);
        }
    }
    method
}

pub fn classify_gh(args: &[String]) -> Option<OperationEffect> {
    let command = args.first()?.as_str();
    let action = args.get(1).map(String::as_str);
    if command == "api" && crate::gh_ref_guard::is_review_thread_lookup(args) {
        return Some(OperationEffect::Read);
    }
    if crate::gh_ref_guard::is_issue_dependency_write(args)
        && args.get(2).is_some_and(|method| method == "DELETE")
    {
        return Some(OperationEffect::Write);
    }
    if crate::gh_ref_guard::is_sub_issue_removal(args) {
        return Some(OperationEffect::Write);
    }
    // The two exact forms `gh_ref_guard` resolves to a branch delete are
    // destructive; anything else that may write a ref is refused by the
    // guard unless acknowledged (#393).
    if matches!(
        crate::gh_ref_guard::assess(args, ""),
        crate::gh_ref_guard::Verdict::PrMerge {
            deletes_head: true,
            ..
        }
    ) || args.first().map(String::as_str) == Some("api")
        && args.get(1).map(String::as_str) == Some("-X")
        && args.get(2).map(String::as_str) == Some("DELETE")
    {
        return Some(OperationEffect::Destructive);
    }
    if command == "api" {
        let method = gh_method(args).unwrap_or_else(|| {
            if has_any(args, &["-f", "--raw-field", "-F", "--field", "--input"]) {
                "POST"
            } else {
                "GET"
            }
        });
        return Some(match method.to_ascii_uppercase().as_str() {
            "GET" | "HEAD" => OperationEffect::Read,
            "DELETE" => OperationEffect::Destructive,
            _ => OperationEffect::Write,
        });
    }
    let read_actions = [
        "list", "view", "status", "diff", "checks", "watch", "download", "get", "token",
    ];
    let destructive_actions = ["delete", "remove", "archive"];
    match command {
        "search" | "status" | "browse" | "--version" | "version" => Some(OperationEffect::Read),
        "auth" => match action {
            Some("status" | "token") => Some(OperationEffect::Read),
            Some("login" | "logout" | "refresh" | "setup-git") => Some(OperationEffect::Write),
            _ => None,
        },
        "pr" | "issue" | "run" | "workflow" | "release" | "repo" | "secret" | "variable"
        | "label" | "cache" | "codespace" | "ssh-key" | "gpg-key" => {
            if action.is_some_and(|value| destructive_actions.contains(&value)) {
                Some(OperationEffect::Destructive)
            } else if action.is_some_and(|value| read_actions.contains(&value)) {
                Some(OperationEffect::Read)
            } else if action.is_some() {
                Some(OperationEffect::Write)
            } else {
                None
            }
        }
        "project" => match action {
            Some("list" | "view" | "item-list" | "field-list") => Some(OperationEffect::Read),
            Some(_) => Some(OperationEffect::Write),
            None => None,
        },
        "extension" | "alias" | "config" => None,
        _ => None,
    }
}
