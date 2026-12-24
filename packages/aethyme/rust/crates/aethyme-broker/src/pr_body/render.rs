//! The default body and its contract lines.

use super::*;

pub(super) fn render_body(
    template: Option<&str>,
    summary: &str,
    summary_present: bool,
    validation: &str,
    contract_lines: &[String],
    commit_list: &str,
    details_omitted: bool,
) -> String {
    let mut body = match template {
        Some(template) => fill_template(template, summary, validation, contract_lines),
        None => {
            let mut body = String::new();
            if summary_present {
                body.push_str(summary.trim());
                body.push_str("\n\n");
            }
            if !contract_lines.is_empty() {
                body.push_str(&contract_lines.join("\n"));
                body.push_str("\n\n");
            }
            body
        }
    };
    body.push_str("Commits:\n");
    body.push_str(commit_list);
    if details_omitted {
        body.push('\n');
        body.push_str(BODY_TRUNCATION_NOTICE);
        body.push('\n');
    }
    body.push_str("\nOpened by aethyme broker push as a draft.\n");
    body
}

/// `Contract decision:` and `Contract justification:` lines from every
/// commit, verbatim and de-duplicated, in commit order.
pub(super) fn contract_lines(commits: &[BodyCommit<'_>]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for commit in commits {
        for line in commit.message.lines() {
            let line = line.trim();
            let lower = line.to_ascii_lowercase();
            if (lower.starts_with("contract decision:")
                || lower.starts_with("contract justification:"))
                && !lines.iter().any(|seen| seen == line)
            {
                lines.push(line.to_string());
            }
        }
    }
    lines
}
