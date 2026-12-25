//! Named ownership claims: which session is driving a repository-wide operation.
//!
//! A lease names a path. A release, a merge chain or a migration has none: it
//! is orchestration, and two sessions driving one release race each other's
//! merges and tags. Observed on 2026-10-02/03: an agent hit its usage limit
//! half-way through v0.8.15, a second session took the release over, and when
//! the first came back the only way to learn who was driving, and whether they
//! still were, was to read the coordinated-operation journal by hand.
//!
//! A claim makes that one `status` line. It informs, and like leases since
//! #489 it refuses exactly one case: the name is held by another session that
//! is working right now -- live activity, or a coordinated operation, inside
//! the idle window. Anything quieter is a takeover that succeeds and says whose
//! claim it replaced and how long that session had been silent.
//!
//! Claims of finished sessions stop counting when the session closes: every
//! read joins live sessions, the rule leases and scopes already follow.

use crate::{AgentView, Broker, BrokerOpError, SessionStatus, StatusAdvice, StatusAdviceSeverity};

mod advice;
mod claims;
mod listing;

pub(crate) use advice::age_label;
pub(crate) use advice::describe_holder;
pub(crate) use advice::ownership_claim_advice;
#[cfg(test)]
use advice::shell_word;

/// Longest claim name accepted. Names are labels such as `release v0.8.15`,
/// shown on one status line; anything longer is a sentence, which belongs in
/// the claim's purpose.
pub const MAX_OWNERSHIP_CLAIM_NAME_CHARS: usize = 80;

/// One open claim as stored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OwnershipClaim {
    pub id: i64,
    /// What is being driven, e.g. `release v0.8.15`.
    pub name: String,
    pub session_id: i64,
    /// Why, in the claimant's words (the `--reason` it claimed with).
    pub purpose: String,
    pub claimed_at: i64,
    /// The session whose claim this one replaced, when it was a takeover.
    pub taken_over_from: Option<i64>,
}

/// A claim joined to what its holder is doing now.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OwnershipClaimView {
    #[serde(flatten)]
    pub claim: OwnershipClaim,
    /// The holder's derived liveness, as `agents` reports it.
    pub holder_status: SessionStatus,
    pub holder_agent: Option<String>,
    pub holder_short_name: Option<String>,
    /// Latest of the holder's session activity and its last coordinated
    /// operation: a release driver's last act is often a merge or a tag.
    pub last_active_at: i64,
    pub last_operation_at: Option<i64>,
    pub last_operation_reason: Option<String>,
    /// Whether the holder counts as working, the one state that refuses a
    /// competing claim.
    pub working: bool,
}

/// What `ownership claim` did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OwnershipClaimReport {
    pub name: String,
    pub session_id: i64,
    /// The session already held this name; only its purpose was updated.
    pub already_held: bool,
    /// The claim this one took over, as it stood just before.
    pub replaced: Option<OwnershipClaimView>,
}

/// Trimmed name, or why it is not one.
pub(crate) fn normalize_claim_name(name: &str) -> Result<String, BrokerOpError> {
    let name = name.trim();
    let reason = if name.is_empty() {
        Some("a claim name cannot be empty")
    } else if name.chars().count() > MAX_OWNERSHIP_CLAIM_NAME_CHARS {
        Some("a claim name is a short label (at most 80 characters); put the detail in --reason")
    } else if name.chars().any(char::is_control) {
        Some("a claim name cannot contain control characters")
    } else {
        None
    };
    match reason {
        Some(reason) => Err(BrokerOpError::InvalidOwnershipClaim {
            name: name.to_string(),
            reason: reason.to_string(),
        }),
        None => Ok(name.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_trimmed_labels() {
        assert_eq!(
            normalize_claim_name("  release v0.8.15 ").unwrap(),
            "release v0.8.15"
        );
        assert!(normalize_claim_name("   ").is_err());
        assert!(normalize_claim_name(&"x".repeat(81)).is_err());
        assert!(normalize_claim_name("a\nb").is_err());
    }

    #[test]
    fn ages_read_in_hours_and_minutes() {
        assert_eq!(age_label(30_000), "under a minute");
        assert_eq!(age_label(5 * 60_000), "5m");
        assert_eq!(age_label(7 * 3_600_000 + 5 * 60_000), "7h05m");
    }

    #[test]
    fn takeover_commands_quote_names_with_spaces() {
        assert_eq!(shell_word("release-v1"), "release-v1");
        assert_eq!(shell_word("release v1"), "'release v1'");
    }
}
