//! The heading and lists of the instructions.

use super::*;

/// `security` -> `Security review`, for the body's own heading.
pub(super) fn review_heading(review_type: &str) -> String {
    let mut chars = review_type.chars();
    match chars.next() {
        Some(first) => format!(
            "{}{} review",
            first.to_uppercase(),
            chars.as_str().replace(['-', '_'], " ")
        ),
        None => "Review".to_string(),
    }
}

/// `["P0", "P1"]` -> `P0 or P1`, so the sentence reads as a sentence.
pub(super) fn join_with_or(labels: &[&str]) -> String {
    match labels {
        [] => String::new(),
        [only] => (*only).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}
