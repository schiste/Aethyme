//! Reading the decision and justification.

use super::*;

/// A stated reason why a reported removal is not an interface change.
///
/// The matcher is a heuristic over diff text: it can see that a tracked name
/// left a removed line, but not whether an entry point left the product. When
/// it is wrong there is otherwise no truthful label -- `none` is refused, and
/// every other label asserts a retirement that did not happen -- so the author
/// is left choosing between mislabelling, rewording code to move a substring,
/// and bypassing the gate. This is the fourth option: say why, on the record.
///
/// It is deliberately not a silencer. The finding is still printed, the
/// justification is printed beside it, and both land in the run log where a
/// reviewer can disagree.
pub fn parse_contract_justification(pr_body: &str) -> Option<String> {
    pr_body.lines().find_map(|line| {
        let rest = line
            .trim()
            .trim_start_matches(['-', '*', '#', ' '])
            .strip_prefix("Contract justification:")
            .or_else(|| {
                line.trim()
                    .trim_start_matches(['-', '*', '#', ' '])
                    .strip_prefix("contract justification:")
            })?;
        let reason = rest.trim();
        (reason.chars().count() >= MIN_JUSTIFICATION_CHARS).then(|| reason.to_string())
    })
}

pub fn parse_contract_decision(pr_body: &str) -> Option<Decision> {
    let mut matches: Vec<Decision> = Vec::new();
    matches.extend(checkbox_decisions(pr_body));
    matches.extend(commit_line_decisions(pr_body));
    if matches.is_empty() {
        return None;
    }
    for tier in [
        Decision::HardDelete,
        Decision::SoftRetire,
        Decision::Introduce,
        Decision::None,
    ] {
        if matches.contains(&tier) {
            return Some(tier);
        }
    }
    matches.first().copied()
}

/// `-\s*\[\s*[xX]\s*\]\s*\*\*(label)\*\*`, case-insensitive.
fn checkbox_decisions(text: &str) -> Vec<Decision> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '-' {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        if !(skip_ws(&chars, &mut cursor)
            && expect(&chars, &mut cursor, '[')
            && skip_ws(&chars, &mut cursor)
            && expect_checked(&chars, &mut cursor)
            && skip_ws(&chars, &mut cursor)
            && expect(&chars, &mut cursor, ']')
            && skip_ws(&chars, &mut cursor)
            && expect(&chars, &mut cursor, '*')
            && expect(&chars, &mut cursor, '*'))
        {
            index += 1;
            continue;
        }
        let start = cursor;
        while cursor < chars.len() && (chars[cursor].is_ascii_alphabetic() || chars[cursor] == '-')
        {
            cursor += 1;
        }
        let label: String = chars[start..cursor].iter().collect();
        if expect(&chars, &mut cursor, '*')
            && expect(&chars, &mut cursor, '*')
            && let Some(decision) = Decision::from_label(&label)
        {
            out.push(decision);
            index = cursor;
            continue;
        }
        index += 1;
    }
    out
}

/// `^\s*Contract decision:\s*(label)\b`, case-insensitive, per line.
pub(super) fn commit_line_decisions(text: &str) -> Vec<Decision> {
    const PREFIX: &str = "contract decision:";
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        // `get` rather than `[..]`: PREFIX.len() is a BYTE offset, and a
        // commit body line whose 18th byte falls inside a multi-byte
        // character (an em dash at column 17, say) would panic the whole
        // checker on a plain string slice. `None` is the right answer
        // anyway — PREFIX is pure ASCII, so a line that does not split
        // cleanly there cannot start with it.
        let Some(head) = trimmed.get(..PREFIX.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(PREFIX) {
            continue;
        }
        let rest = trimmed[PREFIX.len()..].trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphabetic() || c == '-'))
            .unwrap_or(rest.len());
        // `\b` after the label: the token must not continue into another
        // word character. Trailing `-` is part of the label alternatives
        // themselves (`soft-retire`), so the greedy scan above already
        // consumed it.
        if let Some(decision) = Decision::from_label(&rest[..end]) {
            out.push(decision);
        }
    }
    out
}
