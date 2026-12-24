//! Host-scoped shared environments owned by a ref (#1217).
//!
//! A `[[shared]]` environment (e.g. a baseline backend tracking the default
//! branch) serves every worktree whose profile `uses_shared` it, for the cost
//! of one. It is owned by a ref, not a session: session cleanup, finish and
//! the orphan sweep of a worktree never touch it. It is destroyed only by
//! `env shared destroy`, or when its declaration disappears from the default
//! branch's `environments.toml` (removal on a feature branch does not count).
//!
//! It runs from an export of the ref's commit (`git archive`, no worktree),
//! kept under `<host state>/environments/shared/`. When the ref moves it is
//! redeployed by **hold-and-swap**: the new revision is exported and its
//! `build` hooks run in that export while the old one keeps serving; then
//! park (requests to its routes are now held by the proxy), swap the recorded
//! snapshot and source in place, wake. The reservation, namespace and ports
//! are kept, so consumers' URLs never change. A build that fails leaves the
//! old revision serving untouched; a revision that fails to start is rolled
//! back. Either way the failed commit is recorded as the error. A redeploy
//! holds an exclusive host lease for the environment, so the supervisor and
//! `env shared redeploy` never swap it concurrently. A revision whose
//! component set differs from the serving one cannot be swapped in place
//! (new components would never be provisioned) and is recreated instead.
//!
//! **Blue/green (#1274).** A shared environment alternates between two
//! slots, `<name>@<ref>` and `<name>@<ref>#b`, each with its own ports and
//! namespace; `<host state>/environments/shared/<repo>/<name>/serving` names
//! the serving one. Consumers reach it through a stable alias route
//! (`<name>.<repo>.shared.<route_domain>` on the proxy), which only the
//! serving slot answers. A redeploy of an active environment brings the idle
//! slot up at the new revision (build, provision, start, health) while the
//! serving one keeps answering, then moves the pointer and the alias and
//! destroys the old slot: no request is held. When the pool has no room for
//! a second slot, the redeploy falls back to hold-and-swap above. A new slot
//! that fails is destroyed and the serving one is never touched. A
//! `stateful = true` entry (a database) is never redeployed blue/green: the
//! new slot would start without its data, so it always holds and swaps.
//!
//! The declaration is read from the default branch. When it cannot be read
//! (Git fails, the file does not parse), nothing is destroyed; only a file
//! absent from the default branch, or a `[[shared]]` entry removed from it,
//! destroys.

#[cfg(test)]
use super::spec::{RedeployOn, SharedSpec};
#[cfg(test)]
use super::store::{EnvironmentPhase, Transition};
use serde::Serialize;
use std::fs::File;
use std::path::PathBuf;
use std::time::Duration;

mod blue_green;
mod consumers;
mod declared;
mod destroy;
mod directories;
mod exports;
mod inputs;
mod naming;
mod preview;
mod records;
mod redeploy;
mod retry;
mod revision_swap;
mod serving_file;
mod serving_pointer;
mod slots;
mod snapshot;
mod swap;
mod swap_steps;
mod sync;

pub use consumers::consumer_variables;
use declared::declared_spec_for_owner;
pub use declared::{declared_file, default_branch_file};
use directories::home;
pub use exports::is_shared_export_of;
use exports::{export_for, is_export_name, remove_tree};
use inputs::{git, io};
pub use inputs::{inputs_digest, resolve_ref};
pub use naming::alias_host;
use naming::{other_slot, owner_name, shared_operation_key};
pub(super) use preview::preview_snapshot;
use retry::{automatic_retry_after, is_transient};
use serving_file::{open_serving_pointer, serving_file_identity};
pub(super) use serving_pointer::serving_pointer_snapshot;
pub use swap::swap_in_progress;

pub const SHARED_DIRECTORY: &str = "shared";

/// Written into every shared export: the commit it was exported from. An
/// export carries no Git metadata, so this is how destroy proves the
/// directory is the one Aethyme made for the recorded revision.
pub const EXPORT_MARKER: &str = ".aethyme-export-commit";

/// Present in an environment's directory while a redeploy swaps it; the
/// proxy holds requests (and never wakes the old revision) meanwhile.
pub const SWAP_MARKER: &str = "swap.in-progress";

/// A marker whose owner cannot be identified expires after this long.
const SWAP_MARKER_TTL_MS: i64 = 15 * 60 * 1000;

#[derive(Serialize, serde::Deserialize)]
struct SwapOwner {
    pid: i32,
    start_time: Option<u64>,
    at: i64,
}

/// Creates the swap marker and removes it when dropped, however the redeploy
/// ends.
struct SwapGuard {
    path: PathBuf,
}

pub const DEFAULT_MIN_REDEPLOY_INTERVAL: Duration = Duration::from_secs(300);

/// Under an environment's directory: the latest revision a
/// `redeploy_on = "inputs"` entry recorded without redeploying.
pub const INPUTS_REVISION_FILE: &str = "inputs-revision";

/// The second blue/green slot's owner suffix.
const SECOND_SLOT: &str = "#b";

/// In a shared environment's home: the serving slot's owner name.
const SERVING_FILE: &str = "serving";

/// Serving-owner markers are small names, not arbitrary state payloads.
const SERVING_OWNER_MAX_BYTES: u64 = 4096;

/// How long a blue/green redeploy waits for pool capacity for the second
/// slot before falling back to hold-and-swap.
const BLUE_GREEN_CAPACITY_WAIT: Duration = Duration::from_secs(2);

/// An open snapshot of the plain-text owner selected by `SERVING_FILE`.
/// Keeping the file open prevents its inode from being reused while route
/// construction compares the current path with this generation.
pub(super) struct ServingPointerSnapshot {
    owner: Option<String>,
    default_owner: Option<String>,
    identity: Option<ServingFileIdentity>,
    _file: Option<File>,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ServingFileIdentity {
    device: u64,
    inode: u64,
}

// Stable file IDs are not exposed by stable `std` APIs on non-Unix targets.
// There, bounded owner bytes still detect a switch to the other slot, but a
// same-owner atomic replacement can escape detection (the ABA case is not
// qualified on those targets).
#[cfg(not(unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ServingFileIdentity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Redeploy {
    Unchanged {
        commit: String,
    },
    Redeployed {
        from: Option<String>,
        to: String,
    },
    /// The new revision failed; the previous one serves again.
    RolledBack {
        failed: String,
        serving: Option<String>,
        error: String,
    },
    /// Too soon after the last redeploy.
    Deferred {
        until_ms: i64,
    },
    /// Another redeploy of this environment is running.
    InProgress,
}

/// How long a redeploy waits for a wake or park already under way before it
/// swaps.
const PHASE_SETTLE_WAIT: Duration = Duration::from_secs(60);

#[cfg(test)]
mod operation_key_tests {
    use super::{SharedSpec, automatic_retry_after, declared_spec_for_owner, shared_operation_key};
    use crate::environments::spec::RedeployOn;
    use crate::environments::store::{EnvironmentPhase, Transition};

    fn transition(reason: &str, commit: &str, at: i64) -> Transition {
        Transition {
            seq: at,
            env_id: "baseline".into(),
            from: None,
            to: EnvironmentPhase::Active,
            reason: reason.into(),
            actor: "test".into(),
            at,
            detail: Some(serde_json::json!({"failed_commit": commit})),
        }
    }

    #[test]
    fn automatic_failure_backoff_tracks_revision_and_survives_unrelated_events() {
        let mut history = vec![transition("redeploy build failed", "a", 1_000)];
        assert_eq!(automatic_retry_after(&history, "a"), None);
        history.push(transition("other event", "", 2_000));
        history.push(transition("redeploy rolled back", "a", 3_000));
        assert_eq!(
            automatic_retry_after(&history, "a"),
            Some(3_000 + 30 * 60_000)
        );
        assert_eq!(automatic_retry_after(&history, "b"), None);
        history.push(transition("redeploy build failed", "a", 4_000));
        assert_eq!(
            automatic_retry_after(&history, "a"),
            Some(4_000 + 60 * 60_000)
        );
        history.push(transition("redeployed", "", 5_000));
        assert_eq!(automatic_retry_after(&history, "a"), None);
    }

    #[test]
    fn identical_errors_across_revisions_back_off_after_the_new_revision_fails() {
        let mut first = transition("redeploy build failed", "a", 1_000);
        first.detail = Some(serde_json::json!({"failed_commit": "a", "message": "TLS failure"}));
        let mut second = transition("redeploy build failed", "b", 2_000);
        second.detail = Some(serde_json::json!({"failed_commit": "b", "message": "TLS failure"}));
        assert_eq!(automatic_retry_after(&[first.clone()], "b"), None);
        assert_eq!(
            automatic_retry_after(&[first.clone(), second.clone()], "b"),
            Some(2_000 + 30 * 60_000)
        );
        second.detail = Some(serde_json::json!({"failed_commit": "b", "message": "different"}));
        assert_eq!(automatic_retry_after(&[first, second.clone()], "b"), None);
        let older_same_commit = transition("redeploy build failed", "b", 500);
        assert_eq!(
            automatic_retry_after(&[older_same_commit, second], "b"),
            Some(2_000 + 30 * 60_000)
        );
    }

    #[test]
    fn shared_operation_key_is_stable_and_scoped_by_repository_and_name() {
        let baseline = shared_operation_key("repo-a", "baseline");
        assert_eq!(baseline, shared_operation_key("repo-a", "baseline"));
        assert_ne!(baseline, shared_operation_key("repo-b", "baseline"));
        assert_ne!(baseline, shared_operation_key("repo-a", "frontend"));
        assert!(baseline.len() <= 256);
    }

    #[test]
    fn declared_slot_matching_preserves_refs_ending_in_slot_suffix() {
        let declared = [SharedSpec {
            name: "baseline".into(),
            profile: "backend".into(),
            reference: "refs/heads/feature#b".into(),
            idle_seconds: None,
            min_redeploy_interval_seconds: None,
            stateful: false,
            redeploy_on: RedeployOn::Ref,
            inputs: Vec::new(),
        }];
        assert!(declared_spec_for_owner(&declared, "baseline@refs/heads/feature#b").is_some());
        assert!(declared_spec_for_owner(&declared, "baseline@refs/heads/feature").is_some());
        assert!(declared_spec_for_owner(&declared, "baseline@refs/heads/feature#b#b").is_none());
    }
}
