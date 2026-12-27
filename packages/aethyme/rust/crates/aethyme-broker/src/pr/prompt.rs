//! The text an agent is given, and the activity it lists.

use super::*;

pub(super) fn render_agent_prompt(
    options: &PrCheckOptions,
    pr: &PrSummary,
    comments: &[PrActivityItem],
    reviews: &[PrActivityItem],
    failing_checks: &[PrCheckRun],
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "You are {} for PR #{} targeting {}.",
        options.agent_name, pr.number, options.target_branch
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "PR: {}", pr.title);
    if let Some(url) = &pr.url {
        let _ = writeln!(out, "URL: {url}");
    }
    let _ = writeln!(out, "Head branch: {}", pr.head_branch);
    let _ = writeln!(out, "Base branch: {}", pr.base_branch);
    let _ = writeln!(out);
    let _ = writeln!(out, "Task:");
    let _ = writeln!(
        out,
        "1. Fetch the latest PR comments, review threads, reviews, and checks."
    );
    let _ = writeln!(out, "2. Identify actionable feedback and failing checks.");
    let _ = writeln!(
        out,
        "3. Fix the code, add or adjust focused tests, commit, and push."
    );
    let _ = writeln!(
        out,
        "4. Reply to addressed comments and resolve threads only when the fix is actually present."
    );
    let _ = writeln!(out, "5. Report what changed and any remaining blocker.");
    let _ = writeln!(out);
    let _ = writeln!(out, "Suggested commands:");
    let _ = writeln!(out, "gh pr view {} --comments", pr.number);
    let _ = writeln!(out, "gh pr checks {} --watch=false", pr.number);
    let _ = writeln!(out);
    if !comments.is_empty() {
        let _ = writeln!(out, "Recent comments observed by broker:");
        for item in comments.iter().take(10) {
            write_activity_line(&mut out, item);
        }
        let _ = writeln!(out);
    }
    if !reviews.is_empty() {
        let _ = writeln!(out, "Recent reviews observed by broker:");
        for item in reviews.iter().take(10) {
            write_activity_line(&mut out, item);
        }
        let _ = writeln!(out);
    }
    if !failing_checks.is_empty() {
        let _ = writeln!(out, "Failing checks observed by broker:");
        for check in failing_checks.iter().take(10) {
            let _ = writeln!(
                out,
                "- {} status={} conclusion={}",
                check.name,
                check.status.as_deref().unwrap_or("-"),
                check.conclusion.as_deref().unwrap_or("-")
            );
            if let Some(url) = &check.details_url {
                let _ = writeln!(out, "  {url}");
            }
        }
    }
    out
}

fn write_activity_line(out: &mut String, item: &PrActivityItem) {
    let _ = writeln!(
        out,
        "- {} {} by {} state={} updated={}",
        item.kind,
        item.id,
        item.author.as_deref().unwrap_or("-"),
        item.state.as_deref().unwrap_or("-"),
        item.updated_at.as_deref().unwrap_or("-")
    );
    if let Some(url) = &item.url {
        let _ = writeln!(out, "  {url}");
    }
    if let Some(preview) = &item.body_preview {
        let _ = writeln!(out, "  {preview}");
    }
}

pub(super) fn preview(body: &str) -> Option<String> {
    let first = body.lines().find(|line| !line.trim().is_empty())?.trim();
    let mut chars = first.chars();
    let capped = chars.by_ref().take(160).collect::<String>();
    if chars.next().is_some() {
        Some(format!("{capped}..."))
    } else {
        Some(capped)
    }
}

pub(super) fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
