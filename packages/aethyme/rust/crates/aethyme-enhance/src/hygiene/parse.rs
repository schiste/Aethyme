//! Parsing a commit subject and its body sections.

use super::*;

pub(in crate::hygiene) struct ParsedSubject {
    pub(in crate::hygiene) commit_type: String,
    pub(in crate::hygiene) scope: Option<String>,
    pub(in crate::hygiene) summary: String,
}

/// `SUBJECT_PATTERN.match(...)` without a regex dependency. The pattern
/// `^([a-z]+)(?:\(([^)]+)\))?: (.+)$` reduces to: maximal ASCII-lowercase
/// prefix (backtracking it can never help — the boundary char is
/// lowercase, never `(` or `:`), an optional `(scope)` whose scope runs
/// to the FIRST `)` (the class excludes `)` so greedy cannot cross it),
/// then a literal `": "` and a non-empty single-line remainder.
pub(in crate::hygiene) fn parse_subject(
    subject_line: &str,
    errors: &mut Vec<String>,
) -> Option<ParsedSubject> {
    let no_match = |errors: &mut Vec<String>| {
        errors.push("Subject must match `type(scope): summary` or `type: summary`.".to_string());
        None
    };

    let type_end = subject_line
        .char_indices()
        .find(|(_, c)| !c.is_ascii_lowercase())
        .map(|(i, _)| i)
        .unwrap_or(subject_line.len());
    if type_end == 0 {
        return no_match(errors);
    }
    let commit_type = &subject_line[..type_end];
    let rest = &subject_line[type_end..];

    let (scope, remainder) = if let Some(after_paren) = rest.strip_prefix('(') {
        match after_paren.find(')') {
            Some(close) if close > 0 => {
                let scope = &after_paren[..close];
                let after = &after_paren[close + 1..];
                if let Some(summary) = after.strip_prefix(": ") {
                    (Some(scope), summary)
                } else {
                    // Optional-group backtrack: `: ` directly after the type
                    // would have to start at `(` — impossible.
                    return no_match(errors);
                }
            }
            _ => return no_match(errors),
        }
    } else if let Some(summary) = rest.strip_prefix(": ") {
        (None, summary)
    } else {
        return no_match(errors);
    };

    // `.+$`: at least one char, no newline (subject lines are single-line).
    if remainder.is_empty() {
        return no_match(errors);
    }

    if commit_policy(commit_type).is_none() {
        errors.push(format!(
            "Unsupported commit type `{commit_type}`. Allowed types: {}.",
            COMMIT_POLICIES
                .iter()
                .map(|policy| policy.commit_type)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        return None;
    }
    let summary = py_strip(remainder);
    if summary.is_empty() {
        errors.push("Subject summary must not be empty.".to_string());
        return None;
    }
    Some(ParsedSubject {
        commit_type: commit_type.to_string(),
        scope: scope.map(|s| py_strip(s).to_string()),
        summary: summary.to_string(),
    })
}

/// The `Problem:`/`Decision:`/... sections of a whole commit message, parsed
/// exactly as `repo lint-commit-message` reads them. The subject line is
/// skipped; a message without sections yields an empty list.
pub fn commit_message_sections(message: &str) -> Vec<(String, String)> {
    let lines = crate::util::py_splitlines(message.trim());
    parse_sections(&lines[1.min(lines.len())..])
}

/// `_parse_sections`: ordered by first appearance; duplicate headers keep
/// appending to the earlier bucket; content joined then stripped.
pub(in crate::hygiene) fn parse_sections(body_lines: &[&str]) -> Vec<(String, String)> {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current_section: Option<usize> = None;
    for raw_line in body_lines {
        let line = py_rstrip(raw_line);
        if let Some((section, initial_content)) = parse_section_header(line) {
            let index = match sections.iter().position(|(name, _)| name == section) {
                Some(index) => index,
                None => {
                    sections.push((section.to_string(), Vec::new()));
                    sections.len() - 1
                }
            };
            current_section = Some(index);
            if !initial_content.is_empty() {
                sections[index].1.push(initial_content.to_string());
            }
            continue;
        }
        let Some(index) = current_section else {
            continue;
        };
        sections[index].1.push(line.to_string());
    }

    sections
        .into_iter()
        .map(|(name, content_lines)| {
            let text = py_strip(&content_lines.join("\n")).to_string();
            (name, text)
        })
        .collect()
}

fn parse_section_header(line: &str) -> Option<(&'static str, &str)> {
    known_sections().find_map(|section| {
        let remainder = line.strip_prefix(section)?.strip_prefix(':')?;
        if remainder.is_empty() {
            return Some((section, ""));
        }
        remainder
            .chars()
            .next()
            .filter(|character| py_isspace(*character))
            .map(|_| (section, py_strip(remainder)))
    })
}
