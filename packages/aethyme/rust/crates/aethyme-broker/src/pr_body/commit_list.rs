//! The bounded list of commits a body quotes.

use super::*;

pub(super) fn truncate_body_field(text: &str, byte_limit: usize, label: &str) -> (String, bool) {
    if text.len() <= byte_limit {
        return (text.to_owned(), false);
    }
    if byte_limit < BODY_FIELD_TRUNCATION_SUFFIX.len() {
        return (format!("[{label} omitted]"), true);
    }
    let prefix_limit = byte_limit - BODY_FIELD_TRUNCATION_SUFFIX.len();
    let mut prefix_end = prefix_limit.min(text.len());
    while !text.is_char_boundary(prefix_end) {
        prefix_end -= 1;
    }
    let mut bounded = String::with_capacity(prefix_end + BODY_FIELD_TRUNCATION_SUFFIX.len());
    bounded.push_str(&text[..prefix_end]);
    bounded.push_str(BODY_FIELD_TRUNCATION_SUFFIX);
    (bounded, true)
}

pub(super) fn commit_lines(commits: &[BodyCommit<'_>]) -> Vec<String> {
    commits
        .iter()
        .rev()
        .map(|commit| {
            format!(
                "- {} {}\n",
                &commit.sha[..commit.sha.len().min(10)],
                commit.subject
            )
        })
        .collect()
}

pub(super) fn bounded_commit_list(lines: &[String], byte_limit: usize) -> (String, bool) {
    let total_bytes = lines
        .iter()
        .fold(0usize, |total, line| total.saturating_add(line.len()));
    if total_bytes <= byte_limit {
        return (lines.concat(), false);
    }

    let reserve_marker = format!(
        "- {} commits omitted to fit the body size limit.\n",
        lines.len()
    );
    let mut output = String::new();
    for (index, line) in lines.iter().enumerate() {
        let omitted = lines.len() - index;
        let marker = format!("- {omitted} commits omitted to fit the body size limit.\n");
        if output
            .len()
            .saturating_add(line.len())
            .saturating_add(reserve_marker.len())
            <= byte_limit
        {
            output.push_str(line);
        } else {
            if output.len().saturating_add(marker.len()) <= byte_limit {
                output.push_str(&marker);
            }
            return (output, true);
        }
    }
    (output, false)
}
