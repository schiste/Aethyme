//! Reviewed recovery of an exact set of closed checkouts.
//!
//! The batch confirmation binds the same per-checkout content confirmations
//! used by single-session recovery. It never discovers additional targets at
//! apply time, and one protected checkout cannot prevent independent targets
//! from progressing. Every removal still uses the ordinary verified archive
//! and lifecycle-guarded revalidation path.

use crate::{
    Broker, BrokerOpError, CleanupResolveOutcome, SessionCleanupState, SessionOrigin, SessionStatus,
};
use sha2::{Digest, Sha256};

mod apply_removal;
mod plan;
mod target_checks;

use target_checks::batch_digest;
use target_checks::refused;
pub(crate) use target_checks::validated_targets;

pub const CLEANUP_RESOLVE_BATCH_SCHEMA_VERSION: u32 = 1;

pub const MAX_CLEANUP_RESOLVE_BATCH_TARGETS: usize = 4096;

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupResolveBatchTarget {
    pub session_id: i64,
    pub worktree_path: Option<String>,
    pub target_origin: Option<SessionOrigin>,
    /// No confirmation means this item is blocked and has no removal authority.
    pub confirmation: Option<String>,
    /// A terminal ledger row whose exact recorded path is already absent.
    /// This marker grants no removal or archive authority.
    pub already_removed: bool,
    pub preserved_file_bytes: Option<u64>,
    pub unlanded_commits: Option<usize>,
    pub blocker: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupResolveBatchPlan {
    pub schema_version: u32,
    pub repository_path: String,
    pub allow_adopted: bool,
    pub digest: String,
    pub targets: Vec<CleanupResolveBatchTarget>,
    pub apply_command: String,
}

#[derive(Debug, serde::Serialize)]
pub struct CleanupResolveBatchResult {
    pub session_id: i64,
    pub outcome: Option<CleanupResolveOutcome>,
    pub already_removed: bool,
    pub error: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub struct CleanupResolveBatchOutcome {
    pub schema_version: u32,
    pub plan_digest: String,
    pub results: Vec<CleanupResolveBatchResult>,
    pub removed_count: usize,
    /// Replan only these exact IDs to resume a partially completed batch.
    pub remaining_session_ids: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(session_id: i64, confirmation: Option<&str>) -> CleanupResolveBatchTarget {
        CleanupResolveBatchTarget {
            session_id,
            worktree_path: Some(format!("/checkouts/{session_id}")),
            target_origin: Some(SessionOrigin::Spawned),
            confirmation: confirmation.map(str::to_owned),
            already_removed: false,
            preserved_file_bytes: None,
            unlanded_commits: None,
            blocker: None,
        }
    }

    #[test]
    fn exact_targets_are_canonical_and_reject_ambiguous_or_unbounded_inputs() {
        assert_eq!(validated_targets(&[3, 1, 2]).unwrap(), [1, 2, 3]);
        assert!(validated_targets(&[]).is_err());
        assert!(validated_targets(&[0]).is_err());
        assert!(validated_targets(&[-1]).is_err());
        assert!(validated_targets(&[1, 1]).is_err());
        assert!(validated_targets(&vec![1; MAX_CLEANUP_RESOLVE_BATCH_TARGETS + 1]).is_err());
        let ids: Vec<_> = (1..=900).collect();
        assert_eq!(validated_targets(&ids).unwrap(), ids);
    }

    #[test]
    fn confirmation_binds_repository_exact_set_content_and_newly_eligible_items() {
        let original = vec![target(1, Some("first")), target(2, None)];
        let digest = batch_digest("/repo", false, &original);
        assert_ne!(digest, batch_digest("/other-repo", false, &original));
        assert_ne!(digest, batch_digest("/repo", false, &original[..1]));
        assert_ne!(
            digest,
            batch_digest(
                "/repo",
                false,
                &[target(1, Some("changed")), target(2, None)]
            )
        );
        assert_ne!(
            digest,
            batch_digest(
                "/repo",
                false,
                &[target(1, Some("first")), target(2, Some("new"))]
            )
        );
        assert_ne!(digest, batch_digest("/repo", true, &original));
        let mut changed_path = original.clone();
        changed_path[0].worktree_path = Some("/replacement".into());
        assert_ne!(digest, batch_digest("/repo", false, &changed_path));
        let mut changed_origin = original.clone();
        changed_origin[0].target_origin = Some(SessionOrigin::Adopted);
        assert_ne!(digest, batch_digest("/repo", false, &changed_origin));
        let mut completion_change = original.clone();
        completion_change[1].already_removed = true;
        assert_ne!(digest, batch_digest("/repo", false, &completion_change));
        let mut diagnostic_change = original.clone();
        diagnostic_change[1].blocker = Some("a newer diagnostic".into());
        assert_eq!(digest, batch_digest("/repo", false, &diagnostic_change));
    }
}
