//! Error codes and what a request must look like.

use super::*;

impl OutcomeIssueError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidFingerprint(_) => "invalid_fingerprint",
            Self::InvalidRepository(_) => "invalid_repository",
            Self::InvalidRequest(_) => "invalid_request",
            Self::Policy(_) => "invalid_automation_policy",
            Self::Gh(_) => "github_failed",
            Self::Io { .. } => "io",
        }
    }
}

pub(super) fn valid_fingerprint(fingerprint: &str) -> bool {
    !fingerprint.is_empty()
        && fingerprint.chars().count() <= FINGERPRINT_MAX_CHARS
        && fingerprint
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '-'))
}

pub(super) fn valid_repository(repository: &str) -> bool {
    let mut parts = repository.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    ok(owner) && ok(name)
}
