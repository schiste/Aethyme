//! The event catalog: every kind the broker emits, with typed payload
//! constructors. This module is the single source of truth for the event
//! contract — `docs/events-contract.md` documents what this file defines,
//! and emitters elsewhere in the crate must build payloads through these
//! constructors, never with hand-rolled JSON strings.
//!
//! Contract rules (schema_version 1):
//! - Kinds are dotted `<domain>.<what>` strings; existing kinds are never
//!   renamed or repurposed, only added.
//! - Payload fields are additive-only per kind.
//! - Event ids are strictly increasing forever (AUTOINCREMENT — no rowid
//!   reuse, even across deletes/prune), so `--since <id>` cursors are
//!   always safe to resume.

use serde::{Deserialize, Serialize};
use serde_json::json;

mod command_payloads;
mod finish_payloads;
mod gate_cache_payloads;
mod gate_payloads;
mod holder_payloads;
mod instance_matching;
mod instance_witness;
mod landing_payloads;
mod lease_payloads;
mod merge_payloads;
mod operation_payloads;
mod receipt_payloads;
mod recovery_proof;
mod review_payloads;
mod session_change_payloads;
mod session_payloads;

pub use command_payloads::broker_command_outcome_payload;
pub use command_payloads::graph_integrity_checked_payload;
pub use command_payloads::merge_policy_deferred_payload;
pub use command_payloads::session_exit_payload;
pub use finish_payloads::session_checkpoint_reanchored_payload;
pub use finish_payloads::session_finish_cleanup_started_payload;
pub(crate) use finish_payloads::session_finish_cleanup_started_payload_with_proof;
pub use finish_payloads::session_finished_payload;
pub use gate_cache_payloads::GateCacheMissReason;
pub use gate_cache_payloads::gate_cache_bypassed_payload;
pub use gate_cache_payloads::gate_cache_missed_payload;
pub use gate_cache_payloads::gate_policy_trust_payload;
pub(crate) use gate_payloads::gate_cache_hit_payload;
pub use gate_payloads::gate_cached_payload;
pub use gate_payloads::gate_result_payload;
pub use holder_payloads::session_holder_bound_payload;
#[cfg(test)]
use holder_payloads::session_holder_bound_payload_with_task_lease;
pub(crate) use holder_payloads::session_holder_task_lease_downgraded_payload;
pub(crate) use holder_payloads::session_holder_task_lease_heartbeat_payload;
pub(crate) use instance_matching::CheckoutIdentityMatch;
pub(crate) use instance_matching::IDENTITY_CURRENT_UNSUPPORTED;
pub(crate) use instance_matching::IDENTITY_DEVICE_SHARING_CHANGED;
pub(crate) use instance_matching::IDENTITY_GENERATION_CHANGED;
pub(crate) use instance_matching::IDENTITY_INODE_CHANGED;
pub(crate) use instance_matching::IDENTITY_PATH_CHANGED;
pub(crate) use instance_matching::IDENTITY_SAVED_UNSUPPORTED;
pub(crate) use instance_matching::IDENTITY_VOLUME_UUID_DIFFERS;
pub(crate) use instance_matching::IDENTITY_VOLUME_UUID_UNAVAILABLE;
pub(crate) use instance_witness::SpawnedWorktreeInstanceWitness;
pub(crate) use instance_witness::SpawnedWorktreeVolumeUuids;
pub use landing_payloads::OperatorResolutionPayload;
pub use landing_payloads::merge_externally_landed_payload;
pub use landing_payloads::merge_promoted_payload;
pub use lease_payloads::guard_paths_payload;
pub use lease_payloads::lease_path_payload;
pub use lease_payloads::lease_released_payload;
pub use merge_payloads::integration_branch_created_payload;
pub use merge_payloads::integration_refreshed_payload;
pub use merge_payloads::merge_submission_planning_failed_payload;
pub use merge_payloads::merge_submitted_payload;
pub use operation_payloads::FETCH_RECONCILED_OBSERVED_COMPLETION;
pub use operation_payloads::FETCH_RECONCILED_REPEATABLE_AUTO_RESOLVED;
pub use operation_payloads::broker_checkout_fast_forwarded_payload;
pub use operation_payloads::fetch_reconciled_payload;
pub use operation_payloads::fetch_reconciled_payload_from;
pub use operation_payloads::operation_payload;
pub(crate) use receipt_payloads::guarded_exec_receipt_abandoned_payload;
pub use receipt_payloads::guarded_exec_receipt_late_outcome_payload;
pub(crate) use receipt_payloads::operation_orphaned_running_payload;
pub use receipt_payloads::session_holder_gone_payload;
pub(crate) use recovery_proof::FinishCleanupRecoveryProof;
pub use review_payloads::graph_impact_evaluated_payload;
pub use review_payloads::quality_report_publication_payload;
pub use review_payloads::review_lifecycle_abandoned_payload;
pub use review_payloads::review_lifecycle_reassigned_payload;
pub use session_change_payloads::session_abandoned_unpushed_payload;
pub use session_change_payloads::session_context_updated_payload;
pub use session_change_payloads::session_install_recorded_payload;
pub use session_payloads::session_abandoned_payload;
pub use session_payloads::session_registered_payload;
pub use session_payloads::session_reused_payload;
pub use session_payloads::session_task_updated_payload;

// ── kind constants ───────────────────────────────────────────────────
pub const OPERATION_FETCH_RECONCILED: &str = "operation.fetch_reconciled";

pub const OPERATION_INSPECTED: &str = "operation.inspected";

pub const SESSION_REGISTERED: &str = "session.registered";

pub const SESSION_REUSED: &str = "session.reused";

/// The wording or goal of the same session's task changed; its baseline and
/// ownership did not. Payload `{previous, task}`.
pub const SESSION_TASK_UPDATED: &str = "session.task_updated";

/// A session retired by `start --adopt --replace-stale` while its successor
/// kept the same checkout; payload `{"successor_session_id": N}`.
pub const SESSION_REPLACED: &str = "session.replaced";

pub const SESSION_CONTEXT_UPDATED: &str = "session.context_updated";

pub const SESSION_FINISHED: &str = "session.finished";

pub const SESSION_HOLDER_BOUND: &str = "session.holder_bound";

/// The broker first saw a session's holder process gone (#360). Starts the
/// lease stale-grace clock for that holder.
pub const SESSION_HOLDER_GONE: &str = "session.holder_gone";

/// A guarded-exec receipt left `starting` or `running` by a command whose last
/// write predates the host boot was settled as abandoned: no process from
/// before a boot survives it.
pub const GUARDED_EXEC_RECEIPT_ABANDONED: &str = "guarded_exec.receipt_abandoned";

/// A settled-as-abandoned receipt's command reported its outcome late.
pub const GUARDED_EXEC_RECEIPT_LATE_OUTCOME: &str = "guarded_exec.receipt_late_outcome";

/// A coordinated operation still marked `running` was found left behind: its
/// owner process (and any recorded provider process) is proven gone and it
/// went quiet past the stale grace. Recorded when the session closes; the
/// operation's own status and outcome are never changed by it.
pub const OPERATION_ORPHANED_RUNNING: &str = "operation.orphaned_running";

pub const SESSION_INSTALL_RECORDED: &str = "session.install_recorded";

pub const SESSION_FINISH_CLEANUP_STARTED: &str = "session.finish_cleanup_started";

pub const SESSION_CHECKPOINT_REANCHORED: &str = "session.checkpoint_reanchored";

pub const REVIEW_LIFECYCLE_REASSIGNED: &str = "review.lifecycle_reassigned";

pub const REVIEW_LIFECYCLE_ABANDONED: &str = "review.lifecycle_abandoned";

pub const QUALITY_REPORT_PUBLISHED: &str = "quality_report.published";

pub const QUALITY_REPORT_PUBLICATION_FAILED: &str = "quality_report.publication_failed";

pub const BROKER_COMMAND_FAILED: &str = "broker.command.failed";

pub const BROKER_GC_APPLIED: &str = "broker.gc.applied";

pub const BROKER_GC_ARTIFACTS_SWEPT: &str = "broker.gc.artifacts-swept";

/// A detached non-pruning repack was started because the repository's loose
/// objects passed the threshold; the payload carries the estimate.
pub const BROKER_OBJECT_STORE_MAINTENANCE_STARTED: &str = "broker.object_store.maintenance_started";

/// Dead shared preparation-cache entries reclaimed without an operator.
pub const BROKER_GC_PREPARATION_SWEPT: &str = "broker.gc.preparation-swept";

/// A disposable checkout removed by the unattended sweep, with its proof (#588).
pub const BROKER_CLEANUP_AUTO_REMOVED: &str = "broker.cleanup.auto_removed";

pub const BROKER_COMMAND_SUCCEEDED: &str = "broker.command.succeeded";

/// A closed session's uncommitted or unlanded work was written to a verified
/// recovery archive before its worktree was removed.
pub const BROKER_CLEANUP_ARCHIVED: &str = "broker.cleanup.archived";

/// A reviewed `gc apply` removed one recovery archive.
pub const BROKER_GC_RECOVERY_ARCHIVE_REMOVED: &str = "broker.gc.recovery-archive-removed";

/// `broker push` published a session's own branch (and maybe opened a draft PR).
pub const BROKER_SESSION_PUSHED: &str = "broker.session.pushed";

/// `broker sync` rebased or merged a session onto the default branch.
pub const BROKER_SESSION_SYNCED: &str = "broker.session.synced";

/// A verify-only integration branch advanced onto the fetched default branch
/// because it carried nothing of its own (#352).
pub const BROKER_INTEGRATION_REFRESHED: &str = "broker.integration.refreshed";

/// The primary checkout was clean and strictly behind its configured upstream.
pub const BROKER_CHECKOUT_FAST_FORWARDED: &str = "broker.checkout.fast_forwarded";

/// A session was closed with committed work no remote holds, on an explicit
/// `--abandon --reason` under the push lane.
pub const BROKER_SESSION_ABANDONED_UNPUSHED: &str = "broker.session.abandoned_unpushed";

// session.<status> transition kinds are derived from SessionStatus::as_str
// (active/idle/stale/exited/cleaned) by the store.
pub const LEASE_CLAIMED: &str = "lease.claimed";

pub const LEASE_RELEASED: &str = "lease.released";

/// A session asked another to release a lease (#359). The event id is the
/// request id; the outcome events below name it.
pub const LEASE_RELEASE_REQUESTED: &str = "lease.release_requested";

/// The holder acknowledged a release request and released the lease.
pub const LEASE_RELEASE_ACKED: &str = "lease.release_acked";

/// The holder declined a release request, with a reason.
pub const LEASE_RELEASE_DECLINED: &str = "lease.release_declined";

/// The holder was gone past the stale grace; the broker released for it.
pub const LEASE_RELEASE_GRANTED: &str = "lease.release_granted";

pub const LEASE_OVERLAP: &str = "lease.overlap";

/// An explicitly confirmed duplicate closed before edits began.
pub const DUPLICATE_WORK_AVOIDED: &str = "coordination.duplicate_work_avoided";

pub const GUARD_OUT_OF_LEASE_WRITE: &str = "guard.out_of_lease_write";

pub const GUARD_UNTRACKED_ARTIFACT: &str = "guard.untracked_artifact";

// gate.<status> kinds derive from GateStatus::as_str (pass/fail/cancelled/error).
pub const GATE_CACHED: &str = "gate.cached";

pub const GATE_CACHE_BYPASSED: &str = "gate.cache_bypassed";

/// A cacheable gate was looked up and no verdict was reused. Together with
/// `gate.cached` this makes the hit rate `hits / (hits + misses)`; bypassed
/// runs never perform a lookup and are in neither term.
pub const GATE_CACHE_MISSED: &str = "gate.cache_missed";

/// A human approved a repository's gate/prepare policy with `broker trust`.
pub const GATE_POLICY_TRUSTED: &str = "gate.policy_trusted";

/// A repository with gate history was trusted with its current policy the
/// first time the trust check saw it.
pub const GATE_POLICY_TRUST_GRANDFATHERED: &str = "gate.policy_trust_grandfathered";

pub const GRAPH_INTEGRITY_CHECKED: &str = "graph.integrity_checked";

pub const GRAPH_IMPACT_EVALUATED: &str = "graph.impact_evaluated";

// merge.<status> kinds derive from MergeStatus::as_str.
pub const MERGE_INTEGRATION_BRANCH_CREATED: &str = "merge.integration_branch_created";

pub const MERGE_INTEGRATION_REFRESHED: &str = "merge.integration_refreshed";

pub const MERGE_SUBMISSION_PLANNING_FAILED: &str = "merge.submission_planning_failed";

pub const MERGE_POLICY_DEFERRED: &str = "merge.policy_deferred";

/// `session.holder_bound` for a holder that explicitly entered the guarded
/// task-lease protocol. Ordinary start/adopt and legacy rebinding events do
/// not gain an expiry lease until guarded admission upgrades them.
#[cfg(test)]
pub(crate) fn session_holder_task_lease_bound_payload(
    holder: &crate::session_holder::AgentProcess,
    reason: &str,
    previous: Option<&crate::session_holder::AgentProcess>,
) -> String {
    session_holder_bound_payload_with_task_lease(holder, reason, previous, true)
}

impl SpawnedWorktreeInstanceWitness {
    /// The filesystem half of re-proving a schema-2 witness after macOS
    /// renumbered its mounts. Schema 2 saved device numbers without volume
    /// UUIDs, and a restart or remount assigns new ones, so the exact
    /// comparison fails for the same objects forever. This accepts only when
    /// every path, all four inodes and the random root generation written at
    /// spawn are unchanged, and the renumbering kept which of the four objects
    /// shared a device. It is never authority on its own: reclaim also needs
    /// the Git registration proof in `auto_cleanup`.
    #[cfg(test)]
    pub(crate) fn matches_after_device_renumber(&self, current: &Self) -> bool {
        self.compare_checkout_identity(current) == CheckoutIdentityMatch::DeviceRenumber
    }
}

#[cfg(test)]
mod spawned_instance_volume_tests {
    use super::{SpawnedWorktreeInstanceWitness, SpawnedWorktreeVolumeUuids};

    fn witness() -> SpawnedWorktreeInstanceWitness {
        SpawnedWorktreeInstanceWitness {
            schema_version: 3,
            worktree_path: "/work/task".into(),
            worktree_device: 11,
            worktree_inode: 101,
            git_pointer_device: 11,
            git_pointer_inode: 102,
            git_admin_path: "/repo/.git/worktrees/task".into(),
            git_admin_device: 22,
            git_admin_inode: 201,
            git_common_path: "/repo/.git".into(),
            git_common_device: 22,
            git_common_inode: 202,
            root_generation_sha256: Some("a".repeat(64)),
            volume_uuids: Some(SpawnedWorktreeVolumeUuids {
                worktree: [1; 16],
                git_pointer: [1; 16],
                git_admin: [2; 16],
                git_common: [2; 16],
            }),
        }
    }

    #[test]
    fn remount_accepts_saved_volume_and_inode_without_relaxing_snapshot_equality() {
        let saved = witness();
        let mut current = saved.clone();
        current.worktree_device += 10;
        current.git_pointer_device += 10;
        current.git_admin_device += 10;
        current.git_common_device += 10;
        assert!(saved.matches_current_instance(&current));
        assert_ne!(
            saved, current,
            "apply-time snapshots must still notice changes"
        );
        let encoded = serde_json::to_string(&saved).unwrap();
        let decoded = serde_json::from_str::<SpawnedWorktreeInstanceWitness>(&encoded).unwrap();
        assert_eq!(saved, decoded);
    }

    fn uuid_less_witness() -> SpawnedWorktreeInstanceWitness {
        let mut saved = witness();
        saved.schema_version = 2;
        saved.volume_uuids = None;
        saved
    }

    fn renumbered(saved: &SpawnedWorktreeInstanceWitness) -> SpawnedWorktreeInstanceWitness {
        let mut current = witness();
        current.worktree_device = saved.worktree_device + 10;
        current.git_pointer_device = saved.git_pointer_device + 10;
        current.git_admin_device = saved.git_admin_device + 10;
        current.git_common_device = saved.git_common_device + 10;
        current
    }

    #[test]
    fn marker_review_accepts_a_renumbered_mount_that_reclaim_still_refuses() {
        let saved = uuid_less_witness();
        let current = renumbered(&saved);
        assert!(saved.matches_instance_for_marker_review(&current));
        assert!(!saved.matches_current_instance(&current));
    }

    #[test]
    fn marker_review_refuses_replaced_objects_paths_generations_and_volumes() {
        let saved = uuid_less_witness();
        let mutations: &[fn(&mut SpawnedWorktreeInstanceWitness)] = &[
            |v| v.worktree_inode += 1,
            |v| v.git_pointer_inode += 1,
            |v| v.git_admin_inode += 1,
            |v| v.git_common_inode += 1,
            |v| v.worktree_path.push('x'),
            |v| v.git_admin_path.push('x'),
            |v| v.git_common_path.push('x'),
            |v| v.root_generation_sha256 = Some("b".repeat(64)),
            |v| v.root_generation_sha256 = None,
        ];
        for (index, mutate) in mutations.iter().enumerate() {
            let mut current = renumbered(&saved);
            mutate(&mut current);
            assert!(
                !saved.matches_instance_for_marker_review(&current),
                "mutation {index}"
            );
        }

        let with_uuids = witness();
        let mut other_volume = renumbered(&with_uuids);
        other_volume.volume_uuids.as_mut().unwrap().git_common = [3; 16];
        assert!(!with_uuids.matches_instance_for_marker_review(&other_volume));
        assert!(with_uuids.matches_instance_for_marker_review(&renumbered(&with_uuids)));
    }

    #[test]
    fn marker_review_refuses_a_witness_without_a_spawn_generation() {
        let mut saved = uuid_less_witness();
        saved.schema_version = 1;
        saved.root_generation_sha256 = None;
        assert!(!saved.matches_instance_for_marker_review(&renumbered(&saved)));
    }

    #[test]
    fn device_renumber_accepts_a_schema_two_witness_whose_objects_are_unchanged() {
        let saved = uuid_less_witness();
        let current = renumbered(&saved);
        assert!(!saved.matches_current_instance(&current));
        assert!(saved.matches_after_device_renumber(&current));
    }

    #[test]
    fn device_renumber_refuses_each_changed_object_path_and_generation() {
        let saved = uuid_less_witness();
        type Mutation = fn(&mut SpawnedWorktreeInstanceWitness);
        let mutations: &[(&str, Mutation)] = &[
            ("worktree inode", |v| v.worktree_inode += 1),
            ("pointer inode", |v| v.git_pointer_inode += 1),
            ("admin inode", |v| v.git_admin_inode += 1),
            ("common inode", |v| v.git_common_inode += 1),
            ("worktree path", |v| v.worktree_path.push('x')),
            ("admin path", |v| v.git_admin_path.push('x')),
            ("common path", |v| v.git_common_path.push('x')),
            ("generation", |v| {
                v.root_generation_sha256 = Some("b".repeat(64))
            }),
            ("generation missing", |v| v.root_generation_sha256 = None),
        ];
        for (name, mutate) in mutations {
            let mut current = renumbered(&saved);
            mutate(&mut current);
            assert!(!saved.matches_after_device_renumber(&current), "{name}");
        }
    }

    #[test]
    fn device_renumber_refuses_a_changed_device_sharing_pattern() {
        let saved = uuid_less_witness();
        // At spawn the checkout and the repository were on different devices;
        // a checkout now on the repository's own device is a different layout.
        let mut current = renumbered(&saved);
        current.worktree_device = current.git_common_device;
        current.git_pointer_device = current.git_common_device;
        assert!(!saved.matches_after_device_renumber(&current));
        // The admin directory leaving the common directory's device too.
        let mut current = renumbered(&saved);
        current.git_admin_device += 1;
        assert!(!saved.matches_after_device_renumber(&current));
    }

    #[test]
    fn device_renumber_applies_only_to_uuid_less_schema_two_witnesses() {
        // Schema 3 already compares stable volume UUIDs; a mismatch there is a
        // different volume, never a renumbered one.
        let with_uuids = witness();
        let mut other_volume = renumbered(&with_uuids);
        other_volume.volume_uuids.as_mut().unwrap().git_common = [3; 16];
        assert!(!with_uuids.matches_after_device_renumber(&other_volume));
        // Schema 1 has no spawn generation and cannot be re-proven.
        let mut legacy = uuid_less_witness();
        legacy.schema_version = 1;
        legacy.root_generation_sha256 = None;
        assert!(!legacy.matches_after_device_renumber(&renumbered(&legacy)));
    }

    #[test]
    fn remount_refuses_replaced_objects_volumes_paths_and_generations() {
        let saved = witness();
        let mutations: &[fn(&mut SpawnedWorktreeInstanceWitness)] = &[
            |v| v.worktree_inode += 1,
            |v| v.git_pointer_inode += 1,
            |v| v.git_admin_inode += 1,
            |v| v.git_common_inode += 1,
            |v| v.worktree_path.push('x'),
            |v| v.git_admin_path.push('x'),
            |v| v.git_common_path.push('x'),
            |v| v.root_generation_sha256 = Some("b".repeat(64)),
            |v| v.root_generation_sha256 = None,
            |v| v.volume_uuids.as_mut().unwrap().worktree = [3; 16],
            |v| v.volume_uuids.as_mut().unwrap().git_pointer = [3; 16],
            |v| v.volume_uuids.as_mut().unwrap().git_admin = [3; 16],
            |v| v.volume_uuids.as_mut().unwrap().git_common = [3; 16],
            |v| v.volume_uuids.as_mut().unwrap().git_common = [0; 16],
            |v| v.volume_uuids = None,
            |v| v.schema_version = 99,
        ];
        for (index, mutate) in mutations.iter().enumerate() {
            let mut current = saved.clone();
            mutate(&mut current);
            assert!(
                !saved.matches_current_instance(&current),
                "mutation {index}"
            );
        }
    }

    #[test]
    fn legacy_witness_requires_original_device_and_never_infers_a_volume() {
        let current = witness();
        let mut legacy = current.clone();
        legacy.schema_version = 2;
        legacy.volume_uuids = None;
        assert!(legacy.matches_current_instance(&current));
        assert!(legacy.matches_current_instance(&legacy));
        let mut remounted = current.clone();
        remounted.git_admin_device += 1;
        remounted.git_common_device += 1;
        assert!(!legacy.matches_current_instance(&remounted));
        assert!(!current.matches_current_instance(&legacy));
        let mut malformed = legacy.clone();
        malformed.volume_uuids = current.volume_uuids.clone();
        assert!(!malformed.matches_current_instance(&current));
    }

    /// Every one of the four objects gets a new device number, as a remount
    /// of both volumes does.
    fn renumber_every_object(witness: &mut SpawnedWorktreeInstanceWitness) {
        witness.worktree_device += 1000;
        witness.git_pointer_device += 1000;
        witness.git_admin_device += 1000;
        witness.git_common_device += 1000;
    }

    #[test]
    fn identity_with_matching_volume_uuids_survives_a_renumber_of_every_object() {
        use super::CheckoutIdentityMatch;
        let saved = witness();
        assert_eq!(
            saved.compare_checkout_identity(&saved),
            CheckoutIdentityMatch::Exact
        );
        let mut current = saved.clone();
        renumber_every_object(&mut current);
        assert_eq!(
            saved.compare_checkout_identity(&current),
            CheckoutIdentityMatch::VolumeUuid
        );
    }

    #[test]
    fn identity_refuses_any_differing_volume_uuid() {
        use super::{CheckoutIdentityMatch, IDENTITY_VOLUME_UUID_DIFFERS};
        let saved = witness();
        type Mutation = fn(&mut SpawnedWorktreeVolumeUuids);
        let mutations: &[(&str, Mutation)] = &[
            ("worktree", |v| v.worktree = [7; 16]),
            ("pointer", |v| v.git_pointer = [7; 16]),
            ("admin", |v| v.git_admin = [7; 16]),
            ("common", |v| v.git_common = [7; 16]),
        ];
        for (name, mutate) in mutations {
            for renumbered in [false, true] {
                let mut current = saved.clone();
                if renumbered {
                    renumber_every_object(&mut current);
                }
                mutate(current.volume_uuids.as_mut().unwrap());
                assert_eq!(
                    saved.compare_checkout_identity(&current),
                    CheckoutIdentityMatch::Differs(IDENTITY_VOLUME_UUID_DIFFERS),
                    "{name} renumbered={renumbered}"
                );
            }
        }
    }

    /// A platform without a stable volume identifier observes no UUID: a
    /// recorded UUID is then a refusal, never a fallback to the device.
    #[test]
    fn identity_with_a_recorded_uuid_refuses_an_unknown_platform_observation() {
        use super::{CheckoutIdentityMatch, IDENTITY_VOLUME_UUID_UNAVAILABLE};
        let saved = witness();
        let mut unknown = saved.clone();
        unknown.schema_version = 2;
        unknown.volume_uuids = None;
        assert_eq!(
            saved.compare_checkout_identity(&unknown),
            CheckoutIdentityMatch::Differs(IDENTITY_VOLUME_UUID_UNAVAILABLE),
            "same devices"
        );
        renumber_every_object(&mut unknown);
        assert_eq!(
            saved.compare_checkout_identity(&unknown),
            CheckoutIdentityMatch::Differs(IDENTITY_VOLUME_UUID_UNAVAILABLE),
            "renumbered devices"
        );
        // Without any recorded UUID, an unknown platform keeps the exact
        // device comparison for an exact match.
        let legacy = unknown.clone();
        assert_eq!(
            legacy.compare_checkout_identity(&unknown),
            CheckoutIdentityMatch::Exact
        );
    }

    #[test]
    fn identity_of_a_legacy_record_is_a_device_renumber_only_for_the_same_objects() {
        use super::{
            CheckoutIdentityMatch, IDENTITY_DEVICE_SHARING_CHANGED, IDENTITY_GENERATION_CHANGED,
            IDENTITY_INODE_CHANGED, IDENTITY_PATH_CHANGED,
        };
        let saved = uuid_less_witness();
        // Today's observation, with or without UUIDs (macOS or elsewhere).
        for observed_uuids in [true, false] {
            let mut current = witness();
            if !observed_uuids {
                current.schema_version = 2;
                current.volume_uuids = None;
            }
            assert_eq!(
                saved.compare_checkout_identity(&current),
                CheckoutIdentityMatch::Exact
            );
            renumber_every_object(&mut current);
            assert_eq!(
                saved.compare_checkout_identity(&current),
                CheckoutIdentityMatch::DeviceRenumber
            );
            type Mutation = fn(&mut SpawnedWorktreeInstanceWitness);
            let mutations: &[(&str, Mutation)] = &[
                ("worktree inode", |v| v.worktree_inode += 1),
                ("pointer inode", |v| v.git_pointer_inode += 1),
                ("admin inode", |v| v.git_admin_inode += 1),
                ("common inode", |v| v.git_common_inode += 1),
            ];
            for (name, mutate) in mutations {
                let mut changed = current.clone();
                mutate(&mut changed);
                assert_eq!(
                    saved.compare_checkout_identity(&changed),
                    CheckoutIdentityMatch::Differs(IDENTITY_INODE_CHANGED),
                    "{name}"
                );
            }
            let mut moved = current.clone();
            moved.git_admin_path.push('x');
            assert_eq!(
                saved.compare_checkout_identity(&moved),
                CheckoutIdentityMatch::Differs(IDENTITY_PATH_CHANGED)
            );
            let mut replaced = current.clone();
            replaced.root_generation_sha256 = Some("b".repeat(64));
            assert_eq!(
                saved.compare_checkout_identity(&replaced),
                CheckoutIdentityMatch::Differs(IDENTITY_GENERATION_CHANGED)
            );
            let mut regrouped = current.clone();
            regrouped.worktree_device = regrouped.git_common_device;
            regrouped.git_pointer_device = regrouped.git_common_device;
            assert_eq!(
                saved.compare_checkout_identity(&regrouped),
                CheckoutIdentityMatch::Differs(IDENTITY_DEVICE_SHARING_CHANGED)
            );
        }
    }

    fn recovery_proof() -> super::FinishCleanupRecoveryProof {
        let witness = witness();
        super::FinishCleanupRecoveryProof {
            schema_version: 3,
            worktree_path: witness.worktree_path,
            worktree_device: witness.worktree_device,
            worktree_inode: witness.worktree_inode,
            git_pointer_device: witness.git_pointer_device,
            git_pointer_inode: witness.git_pointer_inode,
            git_admin_path: witness.git_admin_path,
            git_admin_device: witness.git_admin_device,
            git_admin_inode: witness.git_admin_inode,
            git_common_path: witness.git_common_path,
            git_common_device: witness.git_common_device,
            git_common_inode: witness.git_common_inode,
            branch_ref: "refs/heads/agent/task".into(),
            head: "1".repeat(40),
            branch_tip: "1".repeat(40),
            root_generation_sha256: witness.root_generation_sha256,
            disposable_ignored_root_prefixes: Vec::new(),
            volume_uuids: witness.volume_uuids,
            ownership_reproof: None,
        }
    }

    #[test]
    fn a_recovery_proof_is_judged_by_the_witness_identity_rule() {
        use super::CheckoutIdentityMatch;
        let saved = recovery_proof();
        assert_eq!(saved.instance_witness(), witness());
        let mut fresh = saved.clone();
        fresh.worktree_device += 1000;
        fresh.git_pointer_device += 1000;
        fresh.git_admin_device += 1000;
        fresh.git_common_device += 1000;
        assert!(saved.equal_apart_from_volume_identity(&fresh));
        assert_eq!(
            saved
                .instance_witness()
                .compare_checkout_identity(&fresh.instance_witness()),
            CheckoutIdentityMatch::VolumeUuid
        );
        // A proof saved before UUIDs were recorded is a legacy record.
        let mut legacy = saved.clone();
        legacy.volume_uuids = None;
        assert_eq!(legacy.instance_witness().schema_version, 2);
        assert!(legacy.equal_apart_from_volume_identity(&fresh));
        assert_eq!(
            legacy
                .instance_witness()
                .compare_checkout_identity(&fresh.instance_witness()),
            CheckoutIdentityMatch::DeviceRenumber
        );
    }

    #[test]
    fn a_recovery_proof_differing_beyond_volume_identity_is_not_rebased() {
        let saved = recovery_proof();
        type Mutation = fn(&mut super::FinishCleanupRecoveryProof);
        let mutations: &[(&str, Mutation)] = &[
            ("worktree inode", |v| v.worktree_inode += 1),
            ("pointer inode", |v| v.git_pointer_inode += 1),
            ("admin inode", |v| v.git_admin_inode += 1),
            ("common inode", |v| v.git_common_inode += 1),
            ("worktree path", |v| v.worktree_path.push('x')),
            ("head", |v| v.head = "2".repeat(40)),
            ("branch tip moved", |v| v.branch_tip = "2".repeat(40)),
            ("branch", |v| v.branch_ref.push('x')),
            ("generation", |v| {
                v.root_generation_sha256 = Some("b".repeat(64))
            }),
        ];
        for (name, mutate) in mutations {
            let mut fresh = saved.clone();
            fresh.worktree_device += 1000;
            mutate(&mut fresh);
            assert!(!saved.equal_apart_from_volume_identity(&fresh), "{name}");
        }
    }

    #[test]
    fn a_recovery_proof_stores_volume_uuids_additively_and_never_its_reproof() {
        let mut proof = recovery_proof();
        proof.ownership_reproof = Some("volume_uuid");
        let encoded = serde_json::to_value(&proof).unwrap();
        assert!(encoded.get("volume_uuids").is_some());
        assert!(encoded.get("ownership_reproof").is_none());
        let decoded: super::FinishCleanupRecoveryProof = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.ownership_reproof, None);
        assert_eq!(decoded.volume_uuids, proof.volume_uuids);
        // A proof written before this field existed still reads, without it.
        let mut legacy = serde_json::to_value(recovery_proof()).unwrap();
        legacy.as_object_mut().unwrap().remove("volume_uuids");
        let decoded: super::FinishCleanupRecoveryProof = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.volume_uuids, None);
        let mut without = recovery_proof();
        without.volume_uuids = None;
        assert!(
            serde_json::to_value(&without)
                .unwrap()
                .get("volume_uuids")
                .is_none()
        );
    }
}
