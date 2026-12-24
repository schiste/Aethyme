//! A commit message without its trailers.

use super::*;

fn without_trailers(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let lower = line.trim().to_ascii_lowercase();
            !TRAILER_PREFIXES
                .iter()
                .any(|prefix| lower.starts_with(prefix))
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// The summary prose and the validation prose the commits carry.
pub(super) fn commit_prose(task: Option<&str>, commits: &[BodyCommit<'_>]) -> (String, String) {
    let mut summary: Vec<String> = Vec::new();
    let mut validation: Vec<String> = Vec::new();
    if let Some(task) = task.map(str::trim).filter(|task| !task.is_empty()) {
        summary.push(task.to_string());
    }
    let several = commits.len() > 1;
    for commit in commits {
        let sections = aethyme_enhance::hygiene::commit_message_sections(commit.message);
        let mut parts: Vec<String> = Vec::new();
        for (name, text) in &sections {
            let text = without_trailers(text);
            if text.is_empty() {
                continue;
            }
            if name == "Validation" {
                validation.push(if several {
                    format!("{}: {text}", commit.subject)
                } else {
                    text
                });
            } else if matches!(name.as_str(), "Problem" | "Decision" | "Rationale") {
                parts.push(format!("**{name}:** {text}"));
            }
        }
        if parts.is_empty() {
            // A sectionless commit still names what it did, unless it is the
            // only commit and the task already says so.
            if several || summary.is_empty() {
                summary.push(format!("- {}", commit.subject));
            }
        } else if several {
            summary.push(format!("**{}**\n\n{}", commit.subject, parts.join("\n\n")));
        } else {
            summary.push(parts.join("\n\n"));
        }
    }
    (summary.join("\n\n"), validation.join("\n\n"))
}
