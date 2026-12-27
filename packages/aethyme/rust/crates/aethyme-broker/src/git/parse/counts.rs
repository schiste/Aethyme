//! Commit counts.

use super::*;

// A missing or malformed observation is unknown, never evidence of zero.
// Do not include provider stdout in the diagnostic: it may contain unrelated
// wrapper output, control characters or sensitive host information.
pub(in super::super) fn parse_commit_count<T: std::str::FromStr>(
    text: &str,
) -> Result<T, GitError> {
    let text = text.trim();
    let invalid = || GitError::UntrustedOutput {
        detail: "git rev-list returned an invalid commit count".to_string(),
    };
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    text.parse().map_err(|_| invalid())
}

pub(in super::super) fn parse_symmetric_commit_counts(text: &str) -> Result<(u64, u64), GitError> {
    let invalid = || GitError::UntrustedOutput {
        detail: "git rev-list returned invalid symmetric commit counts".to_string(),
    };
    let (left, right) = text.trim().split_once('\t').ok_or_else(invalid)?;
    Ok((parse_commit_count(left)?, parse_commit_count(right)?))
}
