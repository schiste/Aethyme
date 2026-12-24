//! Report status, error codes and fingerprints.

use super::*;

impl OutcomeReport {
    /// Whether any action was refused or failed.
    pub fn incomplete(&self) -> bool {
        self.actions
            .iter()
            .any(|action| matches!(action.status, "refused" | "failed"))
    }
}

impl OutcomeReportError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoRule(_) => "no_outcome_rule",
            Self::InvalidRequest(_) => "invalid_request",
        }
    }
}

/// The automation note sender for a source: `prebuild:db-template` sends as
/// `automation:prebuild.db-template`.
pub fn outcome_note_sender(source: &str) -> String {
    format!(
        "{}{}",
        crate::broker::lifecycle::AUTOMATION_SENDER_PREFIX,
        source.replace(':', ".")
    )
}

/// `outcome:<source>[:<key>]`.
pub fn outcome_fingerprint(source: &str, key: Option<&str>) -> String {
    match key {
        Some(key) => format!("outcome:{source}:{key}"),
        None => format!("outcome:{source}"),
    }
}
