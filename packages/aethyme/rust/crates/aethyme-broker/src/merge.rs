//! Merge simulation and verification queue (Phase 5).
//!
//! Flow: `submit` snapshots a session's head into the queue, simulates the
//! merge onto the fetched default branch (`git merge-tree`, no worktree
//! mutation), and — when clean — runs the affected gates on the materialized
//! merged tree in a throwaway worktree. Conflicts reject the submission
//! *before any gate runs* and write actionable instructions into the
//! session's worktree (the broker messages the agent — decision 2026-07-10).
//!
//! Boundary contract: submit verifies and reports; it never moves a ref.
//! Work lands through each session's own pull request. Local promotion onto
//! an integration branch was removed; a repository without a fetched default
//! branch still verifies against its local integration ref, which follows the
//! main checkout's HEAD.

use crate::broker::{Broker, BrokerOpError};
use crate::gates::GateRunOutcome;
use crate::git::GitRepo;
use crate::types::{MergeQueueEntry, MergeStatus, VerificationCandidate};
pub(crate) use batch::BatchRequest;
pub use batch::{BatchMember, QueuedBatchReceipt};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod action_required;
mod baseline;
#[path = "merge_batch.rs"]
mod batch;
mod build_plan;
mod candidate_commit;
mod committed_config;
mod conflict_report;
mod content_empty;
mod default_branch_config;
mod early_sink;
mod early_verification;
mod history_view;
mod integration_head;
mod integration_view;
pub(crate) mod knowledge;
mod leftover_integration;
mod owned_merges;
mod plan_queries;
mod plan_reuse;
mod preflight;
mod preverify;
mod promote_config;
mod provenance;
mod replay;
mod repository_config;
mod session_identity;
mod simulate;
mod simulate_against;
mod submit_entry;
mod submit_queue;
mod verdict;
mod verification_head;

use action_required::clear_action_required;
use action_required::write_action_required;
pub(crate) use baseline::session_baseline;
use candidate_commit::append_verification_contract;
use candidate_commit::mint_verification_candidate;
use committed_config::committed_config_text;
pub(crate) use committed_config::committed_repository_config_checked;
pub(crate) use committed_config::repository_config_from_default_observation;
use default_branch_config::committed_config_from_default;
use history_view::read_plain_history_view;
use owned_merges::submission_planning_failure_class;
use plan_reuse::build_or_reuse_submission_plan;
use plan_reuse::capture_submission_plan_history_view;
use plan_reuse::read_submission_history_view;
use plan_reuse::validate_submission_history_view;
use replay::with_parent;
pub(crate) use repository_config::repository_config_checked;
pub(crate) use repository_config::repository_config_text;
use repository_config::repository_config_with_fallback;
pub(crate) use repository_config::repository_config_with_source;
use session_identity::promotion_subject;
pub(crate) use session_identity::require_session_checkout_identity;
use verdict::gate_verdict;

/// Bounds for the conflict report's integration-side history: the newest
/// first-parent commits read, the commits kept per path, and the Git budget.
/// The history is a hint, so running out of either yields a shorter list.
const CONFLICT_HISTORY_MAX_COMMITS: usize = 2_000;

const CONFLICT_HISTORY_PER_PATH: usize = 20;

const CONFLICT_HISTORY_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

pub const DEFAULT_INTEGRATION_BRANCH: &str = "aethyme/integration";

pub const ACTION_REQUIRED_RELPATH: &str = ".aethyme/broker-action-required.md";

const PROMOTION_SUBJECT_MAX_CHARS: usize = 72;

const VERIFY_ONLY_FALLBACK_REASON: &str = "no fetched default branch to verify against; verified against the \
     integration branch instead (set the main checkout's upstream or fetch it)";

/// How many merge verifications may run at once in one repository. Each slot
/// is a full checkout, and gates that share a build cache still serialise on
/// its resource lease, so this bounds disk and contention rather than promising
/// that many times the throughput.
///
/// A slot holder never waits for gate admission (host load, owner locks, host
/// resources): a gate that would wait gives its slot back and takes one again
/// once it holds what it waited for (`gates::VerificationSlotHandoff`), so a
/// long build holding a shared cache cannot fill the pool with submits that
/// are only queued behind it.
const MERGE_VERIFICATION_SLOTS: usize = 4;

/// The pool every submit verification draws its slot from.
const MERGE_VERIFICATION_NAMESPACE: &str = "merge-sim";

/// `[promote]` section of `.aethyme/config.toml`.
///
/// Local promotion was removed: every repository verifies and reports, and a
/// session's work lands through its own pull request. `branch` names the local
/// integration ref. Sessions are never cut from it; only a repository with no
/// fetched default branch still verifies against it, and only while it holds
/// nothing the local default branch lacks (see `Broker::submission_base`).
/// A `mode` that used to
/// promote (`auto`, `manual`) or `promote_on_submit = true` still parses so an
/// old configuration keeps working; it is ignored and reported once by
/// `broker status` so the operator can delete it.
#[derive(Debug, Clone)]
pub struct PromoteConfig {
    pub branch: String,
    /// The retired promoting setting this configuration still carries, as
    /// written (`mode = "auto"`, `mode = "manual"`, `promote_on_submit = true`).
    /// Ignored; only reported.
    pub ignored_promotion_setting: Option<String>,
    /// The retired `[publication] allow_break_glass` setting, as written
    /// (`allow_break_glass = true`), read from the same configuration so
    /// `broker status` can say to delete it. It authorized the deleted
    /// `ship execute --break-glass`; ignored, only reported.
    pub ignored_break_glass_setting: Option<String>,
}

/// The refs a session's own changes are measured from. The same for every
/// session, so resolve them once per pass and share them.
#[derive(Debug, Clone, Default)]
pub(crate) struct BaselineRefs {
    /// The fetched default branch's commit, when there is one.
    pub(crate) upstream: Option<String>,
    /// The integration branch's commit. Resolved only where there is no
    /// fetched default branch: it is then the only local base.
    pub(crate) integration: Option<String>,
}

/// Result of one submit: the queue entry after simulate (+ gates when
/// clean, + promotion when auto mode and verified).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionGateVerificationStatus {
    NotRun,
    NoConfiguration,
    NoGatesTriggered,
    Passed,
    Failed,
    /// A selected gate could not judge the change because the host could not
    /// run it -- contended, out of disk, or killed. Not a verdict on the diff.
    Deferred,
}

/// What a submission's gates say about the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateVerdict {
    Passed,
    /// Every gate that did not pass was stopped by the host, so nothing judged
    /// the change. See `GateRunOutcome::is_host_fault`.
    Deferred,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmissionGateVerification {
    pub status: SubmissionGateVerificationStatus,
    pub configured_gates: usize,
    pub selected_gates: usize,
    pub executed_gates: usize,
    pub cached_gates: usize,
}

#[derive(Debug, serde::Serialize)]
pub struct SubmitOutcome {
    pub entry: MergeQueueEntry,
    pub submission_plan: SubmissionPlan,
    pub conflicts: Vec<String>,
    pub conflict_details: Vec<SubmissionConflict>,
    pub gate_outcomes: Vec<GateRunOutcome>,
    /// Native deployment-integrity verification for repositories that
    /// explicitly declare committed graph fragments authoritative.
    pub graph_integrity: Option<crate::GraphIntegrityOutcome>,
    /// Queue status describes promotion eligibility; this field describes
    /// whether gates actually supplied verification evidence.
    pub gate_verification: SubmissionGateVerification,
    /// Why a verified submission was not promoted, when it was not. `None`
    /// when it was promoted, or when it did not pass.
    pub promotion_suppressed: Option<String>,
    /// True when every pending session-owned commit is already represented
    /// by integration or produces no tree change. No gate or promotion runs
    /// for this outcome.
    pub no_changes: bool,
    pub promoted: bool,
    /// Other sessions' leases on this submission's paths that did not block
    /// it, each with the severity and reason it was judged by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lease_warnings: Vec<crate::LeaseBlocker>,
    /// The commit this submission was simulated and gated against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_against: Option<VerificationBase>,
    /// An exact group-only result from explicit queued submission. No
    /// individual verdict or authorization is carried by this receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_batch: Option<QueuedBatchReceipt>,
}

/// What a submission is simulated and gated against.
///
/// Nothing is promoted: each session lands through its own pull request, so
/// the base that predicts the merge is the fetched default branch. Without
/// one, the local integration branch (which follows the main checkout) stands
/// in, unless it holds commits the local default branch lacks; then the local
/// default branch sessions are cut from is the base.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VerificationBase {
    /// `upstream` (the fetched default branch), `integration`, or
    /// `local_default` (the local default branch).
    pub source: &'static str,
    /// The ref verified against, e.g. `origin/main`, `aethyme/integration` or
    /// `main`.
    pub reference: String,
    pub commit: String,
    /// Why the base is not the fetched default branch: there is none to
    /// verify against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

/// A submission whose replay onto its verification base changes nothing, and
/// the base, plan and resulting tree that showed it.
struct ContentEmptySubmission {
    verification: VerificationBase,
    plan: SubmissionPlan,
    tree: String,
}

/// [`VerificationBase::source`] for the fetched default branch.
pub const VERIFIED_AGAINST_UPSTREAM: &str = "upstream";

/// [`VerificationBase::source`] for the integration branch.
pub const VERIFIED_AGAINST_INTEGRATION: &str = "integration";

/// [`VerificationBase::source`] for the local default branch: a repository
/// with no fetched default branch whose integration branch holds commits that
/// branch lacks verifies against what its sessions are cut from instead.
pub const VERIFIED_AGAINST_LOCAL_DEFAULT: &str = "local_default";

/// An integration branch holding commits the local default branch lacks, in a
/// repository with no fetched default branch: what local promotion left behind
/// before it was removed. Nothing moves either ref; `status` names the
/// reconciliation and submit verifies against the local default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IntegrationAheadOfLocalDefault {
    pub branch: String,
    pub integration: String,
    /// Short name of the local default branch, e.g. `main`.
    pub default_branch: String,
    pub default_commit: String,
    /// Commits integration holds that the local default branch lacks.
    pub ahead: u64,
}

/// Whether a commit belongs to the session's recorded work boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionCommitOwnership {
    SessionOwned,
    InheritedFromRecordedBaseline,
    Ambiguous,
}

/// How a commit relates to the current integration history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionIntegrationState {
    Pending,
    AlreadyIntegratedByAncestry,
    AlreadyIntegratedByStablePatchIdentity,
    Ambiguous,
}

/// Full-SHA provenance for one commit carried by a submission.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmissionCommitProvenance {
    pub commit: String,
    pub parents: Vec<String>,
    pub ownership: SubmissionCommitOwnership,
    pub integration_state: SubmissionIntegrationState,
    pub patch_id: Option<String>,
    pub matching_integration_commits: Vec<String>,
}

/// Read-only explanation of the history a submit would currently carry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmissionPlan {
    pub session_id: i64,
    pub recorded_baseline: Option<String>,
    pub session_head: String,
    /// Effective commit used as the plan base: integration in promoting
    /// repositories, or the fetched default branch in verify-only mode.
    pub integration_head: String,
    pub safe: bool,
    pub commits: Vec<SubmissionCommitProvenance>,
    /// Repository-relative paths whose final content would differ after
    /// replaying the pending session-owned patches onto integration.
    pub merged_tree_paths: Vec<String>,
    pub warnings: Vec<String>,
}

/// Inputs that determine commit provenance in `build_submission_plan`.
/// Kept beside, rather than inside, the public plan so reusing one within a
/// single submit does not change the serialized plan contract.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SubmissionPlanInputs {
    session_id: i64,
    session_head: String,
    integration_head: String,
    accepted_session_head: Option<String>,
    diff_base: Option<String>,
    adoption_base: Option<String>,
}

/// A preflight plan that may be reused only by the submit invocation that
/// produced it, and only after all of its inputs are reread unchanged.
#[derive(Debug)]
struct PreparedSubmissionPlan {
    inputs: SubmissionPlanInputs,
    plan: SubmissionPlan,
}

/// A plan that can be reused only if its history view is proven unchanged
/// when it is consumed (`validate_submission_history_view`).
struct PreparedSubmissionReuse {
    prepared: PreparedSubmissionPlan,
    history_view: HistoryViewSnapshot,
}

/// What a submission plan depends on besides the object IDs and session rows
/// `SubmissionPlanInputs` already pins: the Git history view. Commit objects
/// are immutable, so in the plain view (no replace refs, grafts or shallow
/// boundary) a plan is a pure function of those inputs. Only a coordinated
/// repository-wide Git write can change the view -- every narrow profile
/// refuses a shallow repository and writes one exact branch or tracking ref --
/// so the view is unchanged between two readings when the plain view held at
/// both and no such write ran in between. `generation` and `pending` let the
/// second reading prove the latter from the operation journal.
#[derive(Debug, Clone)]
struct HistoryViewSnapshot {
    repository: String,
    generation: i64,
    pending: Vec<i64>,
}

/// Base references resolved for one queue-entry simulation.
struct SimulationBase {
    base: String,
    pre_refresh: Option<String>,
}

/// One reading of the history view: what a plan or replay is about to run
/// under, or why it cannot be read.
enum HistoryViewRead<T> {
    Read(T),
    /// Nothing to coordinate against: no canonical coordination key, or the
    /// view is already overridden (replace refs, grafts, shallow), as on every
    /// submit before this check existed in such a repository.
    NotApplicable(&'static str),
    /// A repository-wide writer holds or waits for the lanes, one is running
    /// or unresolved, or the journal could not be read.
    Unavailable(&'static str),
}

const VIEW_NO_COORDINATION_KEY: &str = "the repository has no canonical coordination key";

const VIEW_OVERRIDDEN: &str =
    "the Git history view is overridden (replace refs, grafts or a shallow boundary)";

const VIEW_LANES_BUSY: &str = "a repository-wide Git write holds or is waiting for the Git lanes";

const VIEW_WIDE_WRITE_UNRESOLVED: &str = "a repository-wide Git write is running or unresolved";

const VIEW_UNREADABLE: &str = "the operation journal or the coordination key could not be read";

const VIEW_LANES_UNOPENABLE: &str = "the Git lane lock files could not be opened";

const VIEW_WIDE_WRITE_RAN: &str =
    "a repository-wide Git write ran while submit planned and replayed";

/// How long a consumer-side reading waits, polling, for a repository-wide
/// writer to release the lanes before it counts as unavailable. Such writes
/// (a non-strict push, `git replace`) take seconds; submit waits on them,
/// briefly, rather than refuse. Preflight never waits: reuse is optional there.
const CONSUMER_VIEW_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Time submit holds the shared Git lanes to read the history view
/// (`submit_plan_reuse_snapshot_hold` in phase timings), before preflight
/// planning and before a consumer-side build.
const PLAN_REUSE_SNAPSHOT_HOLD: &str = "submit_plan_reuse_snapshot_hold";

/// Time submit holds the shared Git lanes to prove that view unchanged: before
/// reusing the plan, and again after the replay and base-tree capture.
const PLAN_REUSE_VALIDATE_HOLD: &str = "submit_plan_reuse_validate_hold";

/// Counted when the preflight plan was reused.
const PLAN_REUSE_REUSED: &str = "submit_plan_reuse_reused";

/// Counted when the history view could not be proven unchanged before reuse
/// and the plan was built again instead.
const PLAN_REUSE_INVALIDATED: &str = "submit_plan_reuse_invalidated";

/// Counted when the view was unchanged but the base or a session input moved
/// while submit planned, so the plan was built again against the new inputs.
const PLAN_REUSE_INPUTS_MOVED: &str = "submit_plan_reuse_inputs_moved";

/// Counted when the view could not be read before planning (lane busy, wide
/// writer running or waiting, overridden history, no canonical key).
const PLAN_REUSE_UNAVAILABLE: &str = "submit_plan_reuse_unavailable";

/// Counted when the replay and base tree were proven to have run under the
/// view read before them, the first time.
const REPLAY_VIEW_VALIDATED: &str = "submit_plan_reuse_replay_validated";

/// Counted when they could not be, and the one rebuild and replay was proven.
const REPLAY_VIEW_REBUILT: &str = "submit_plan_reuse_replay_rebuilt";

/// Counted when the rebuild could not be proven either, and submit refused.
const REPLAY_VIEW_REFUSED: &str = "submit_plan_reuse_replay_refused";

/// Counted when the repository has nothing to coordinate the view against (no
/// canonical key, or an already overridden view) and the replay ran as before.
const REPLAY_VIEW_UNCOORDINATED: &str = "submit_plan_reuse_replay_uncoordinated";

/// Provenance and recovery guidance for one surviving replay conflict.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmissionConflict {
    pub path: String,
    pub originating_commit: String,
    pub ownership: SubmissionCommitOwnership,
    pub integration_side_commits: Vec<String>,
    pub remediation: String,
    pub commands: Vec<String>,
}

pub(crate) struct SubmissionReplay {
    /// A proven source DAG to retain as the verification commit's second parent.
    history_parent: Option<String>,
    pub(crate) tree: String,
    pub(crate) conflicts: Vec<String>,
    pub(crate) conflict_details: Vec<SubmissionConflict>,
}

#[derive(serde::Serialize)]
pub(crate) struct EarlyVerification {
    state: &'static str,
    gates: Vec<GateRunOutcome>,
}

struct EarlyGateProgress(std::sync::atomic::AtomicBool);

/// A sync merge replayed in one step for every commit on its session side.
struct CoveringSyncMerge {
    merge: String,
    integration_parent: String,
    session_side: BTreeSet<String>,
}

#[cfg(test)]
mod verdict_tests {
    /// Local promotion was removed. A promoting setting still parses, is
    /// ignored, and is remembered only so status can say to delete it;
    /// `verify-only` and no setting at all carry nothing.
    #[test]
    fn a_retired_promoting_setting_parses_and_is_only_remembered() {
        use super::PromoteConfig;

        let ignored =
            |text: Option<&str>| PromoteConfig::from_text(text).0.ignored_promotion_setting;
        let warning = |text: Option<&str>| PromoteConfig::from_text(text).1;
        assert_eq!(ignored(None), None);
        assert_eq!(ignored(Some("[promote]\nbranch = \"x\"\n")), None);
        assert_eq!(ignored(Some("[promote]\nmode = \"verify-only\"\n")), None);
        assert_eq!(warning(Some("[promote]\nmode = \"verify-only\"\n")), None);
        assert_eq!(
            ignored(Some("[promote]\nmode = \"auto\"\n")).as_deref(),
            Some("mode = \"auto\"")
        );
        assert_eq!(warning(Some("[promote]\nmode = \"auto\"\n")), None);
        assert_eq!(
            ignored(Some("[promote]\nmode = \"manual\"\n")).as_deref(),
            Some("mode = \"manual\"")
        );
        assert_eq!(
            ignored(Some("[promote]\npromote_on_submit = true\n")).as_deref(),
            Some("promote_on_submit = true")
        );
        assert_eq!(
            PromoteConfig::from_text(Some("[promote]\nmode = \"auto\"\nbranch = \"x\"\n"))
                .0
                .branch,
            "x"
        );
        assert!(
            warning(Some("[promote\n")).is_some(),
            "a broken file still warns"
        );
    }

    /// `[publication] allow_break_glass` gated the deleted break-glass ship.
    /// It still parses and is remembered only so status can say to delete it.
    #[test]
    fn a_retired_break_glass_setting_is_only_remembered() {
        use super::PromoteConfig;

        let ignored =
            |text: Option<&str>| PromoteConfig::from_text(text).0.ignored_break_glass_setting;
        assert_eq!(ignored(None), None);
        assert_eq!(ignored(Some("[publication]\nmode = \"direct\"\n")), None);
        assert_eq!(
            ignored(Some("[publication]\nallow_break_glass = true\n")).as_deref(),
            Some("allow_break_glass = true")
        );
        assert_eq!(
            ignored(Some("[publication]\nallow_break_glass = false\n")).as_deref(),
            Some("allow_break_glass = false")
        );
        assert_eq!(
            PromoteConfig::from_text(Some("[publication]\nallow_break_glass = true\n")).1,
            None,
            "a retired key is not an invalid configuration"
        );
    }

    use super::{GateVerdict, gate_verdict};
    use crate::gates::GateRunOutcome;
    use crate::types::{GateEnvironment, GateFailureClass, GateStatus};

    fn outcome(
        status: GateStatus,
        class: Option<GateFailureClass>,
        host_fault: bool,
    ) -> GateRunOutcome {
        GateRunOutcome {
            gate: "g".into(),
            run_id: None,
            tree_hash: "t".into(),
            definition_hash: "d".into(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            status,
            failure_class: class,
            cached: false,
            exit_code: None,
            duration_ms: Some(0),
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: None,
            environment: GateEnvironment::default(),
            host_fault,
            environment_text_test_failure: false,
        }
    }

    fn pass() -> GateRunOutcome {
        outcome(GateStatus::Pass, None, false)
    }

    fn host() -> GateRunOutcome {
        outcome(
            GateStatus::Error,
            Some(GateFailureClass::ResourceContention),
            true,
        )
    }

    fn real() -> GateRunOutcome {
        outcome(GateStatus::Fail, Some(GateFailureClass::TestFailure), false)
    }

    #[test]
    fn a_host_fault_alone_defers() {
        assert_eq!(gate_verdict(&[pass(), host()]), GateVerdict::Deferred);
    }

    /// The property deferral must never break: a genuine failure anywhere in
    /// the outcomes is a rejection, whatever else the host did.
    #[test]
    fn a_real_failure_is_never_masked_by_a_host_fault() {
        assert_eq!(gate_verdict(&[host(), real()]), GateVerdict::Failed);
        assert_eq!(gate_verdict(&[real(), host()]), GateVerdict::Failed);
    }

    /// Classified like a host problem from its log, but not observed by the
    /// broker: still a verdict.
    #[test]
    fn a_host_looking_class_without_the_observed_flag_fails() {
        let inferred = outcome(GateStatus::Error, Some(GateFailureClass::Timeout), false);
        assert_eq!(gate_verdict(&[inferred]), GateVerdict::Failed);
    }

    #[test]
    fn passing_gates_pass() {
        assert_eq!(gate_verdict(&[pass(), pass()]), GateVerdict::Passed);
    }
}

#[cfg(test)]
mod promotion_ref_tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.test")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn commit(dir: &Path, name: &str) -> String {
        std::fs::write(dir.join(name), name).unwrap();
        git(dir, &["add", name]);
        git(dir, &["commit", "-q", "-m", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn an_ambiguous_committed_config_disables_automatic_promotion() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(
            dir.join(".aethyme/config.toml"),
            "[promote]\nmode = \"auto\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".aethyme/config.yaml"),
            "promote:\n  mode: verify-only\n",
        )
        .unwrap();
        git(
            dir,
            &["add", ".aethyme/config.toml", ".aethyme/config.yaml"],
        );
        git(dir, &["commit", "-q", "-m", "ambiguous config"]);
        let committed = git(dir, &["rev-parse", "HEAD"]);
        git(dir, &["update-ref", "refs/remotes/origin/main", &committed]);
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        std::fs::remove_file(dir.join(".aethyme/config.yaml")).unwrap();

        let (config, warning) = PromoteConfig::load_with_warning(dir);
        assert_eq!(config.ignored_promotion_setting, None);
        assert!(
            warning
                .as_deref()
                .is_some_and(|warning| warning.contains("config_ambiguous_format")),
            "{warning:?}"
        );
    }

    #[test]
    fn an_unresolvable_committed_default_does_not_fall_back_to_local_config() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let _base = commit(dir, "README");
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(
            dir.join(".aethyme/config.toml"),
            r#"[promote]
mode = "auto"
"#,
        )
        .unwrap();
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/missing",
            ],
        );

        let error = repository_config_checked(dir).unwrap_err();
        assert_eq!(error.code(), "config_read_failed");
    }

    #[test]
    fn origin_default_must_target_its_remote_tracking_namespace() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let commit = commit(dir, "README");
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/heads/main",
            ],
        );
        git(dir, &["update-ref", "refs/heads/main", &commit]);
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(
            dir.join(".aethyme/config.toml"),
            r#"[promote]
mode = "auto"
"#,
        )
        .unwrap();

        let error = repository_config_checked(dir).unwrap_err();
        assert_eq!(error.code(), "config_read_failed");
    }

    #[cfg(unix)]
    #[test]
    fn committed_config_symlink_is_unresolved_not_working_copy_fallback() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let _base = commit(dir, "README");
        let config_dir = dir.join(".aethyme");
        std::fs::create_dir_all(&config_dir).unwrap();
        symlink("missing-target", config_dir.join("config.toml")).unwrap();
        git(dir, &["add", "-f", ".aethyme/config.toml"]);
        git(dir, &["commit", "-q", "-m", "symlinked config"]);
        let commit = git(dir, &["rev-parse", "HEAD"]);
        git(dir, &["update-ref", "refs/remotes/origin/main", &commit]);
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        std::fs::remove_file(config_dir.join("config.toml")).unwrap();
        std::fs::write(
            config_dir.join("config.toml"),
            "[promote]\nmode = \"auto\"\n",
        )
        .unwrap();

        let error = repository_config_checked(dir).unwrap_err();
        assert_eq!(error.code(), "config_read_failed");
    }

    #[test]
    fn absent_default_and_upstream_still_use_working_copy_config() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let _base = commit(dir, "README");
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(
            dir.join(".aethyme/config.toml"),
            r#"[promote]
mode = "auto"
"#,
        )
        .unwrap();

        let (text, source) = repository_config_checked(dir).unwrap().unwrap();
        assert_eq!(source, "working_copy");
        assert!(text.contains("mode = \"auto\""));
    }

    #[test]
    fn a_resolved_default_without_config_keeps_documented_local_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let commit = commit(dir, "README");
        git(dir, &["update-ref", "refs/remotes/origin/main", &commit]);
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(
            dir.join(".aethyme/config.toml"),
            r#"[promote]
mode = "auto"
"#,
        )
        .unwrap();

        let (text, source) = repository_config_checked(dir).unwrap().unwrap();
        assert_eq!(source, "working_copy");
        assert!(text.contains("mode = \"auto\""));
    }

    #[test]
    fn invalid_promotion_config_does_not_restore_automatic_mode() {
        let (config, warning) = PromoteConfig::from_text(Some("[promote]\nmode = ["));
        assert_eq!(config.ignored_promotion_setting, None);
        assert!(warning.is_some());
    }
}

#[cfg(test)]
mod promotion_subject_tests {
    use super::{PROMOTION_SUBJECT_MAX_CHARS, promotion_subject};

    #[test]
    fn keeps_short_task_names_intact() {
        assert_eq!(
            promotion_subject(42, Some("fix lease refresh")),
            "chore(broker): promote session 42 (fix lease refresh)"
        );
    }

    #[test]
    fn caps_long_task_names_at_the_conventional_subject_limit() {
        let subject = promotion_subject(42, Some(&"long task ".repeat(20)));

        assert!(subject.chars().count() <= PROMOTION_SUBJECT_MAX_CHARS);
        // The cut never leaves a space before the marker.
        assert!(subject.ends_with("...)"), "{subject}");
        assert!(!subject.ends_with(" ...)"), "{subject}");
    }

    #[test]
    fn a_multi_line_task_contributes_only_its_first_line() {
        assert_eq!(
            promotion_subject(42, Some("fix lease refresh\n\nlong details")),
            "chore(broker): promote session 42 (fix lease refresh)"
        );
    }

    #[test]
    fn truncates_unicode_task_names_on_character_boundaries() {
        let subject = promotion_subject(42, Some(&"🚀".repeat(100)));

        assert_eq!(subject.chars().count(), PROMOTION_SUBJECT_MAX_CHARS);
        assert!(subject.ends_with("...)"));
    }
}

#[cfg(test)]
mod verification_candidate_tests {
    use super::mint_verification_candidate;
    use crate::attribution::Attribution;
    use crate::git::GitRepo;
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn commit_file(dir: &Path, name: &str, contents: &str) -> String {
        std::fs::write(dir.join(name), contents).unwrap();
        git(dir, &["add", name]);
        git(dir, &["commit", "-q", "-m", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn mints_a_typed_candidate_without_gate_configuration_or_execution() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Candidate Test"]);
        git(root, &["config", "user.email", "candidate@example.invalid"]);
        let base = commit_file(root, "base.txt", "base\n");
        let input = commit_file(root, "change.txt", "change\n");
        let tree = git(root, &["write-tree"]);
        assert!(!aethyme_config::config_exists(
            &root.join(aethyme_config::CONFIG_DIR),
            "gates"
        ));

        let repo = GitRepo::discover(root).unwrap();
        let candidate = mint_verification_candidate(
            &repo,
            &base,
            vec![input.clone()],
            &tree,
            "test verification candidate",
            &Attribution::broker_only(),
            None,
        )
        .unwrap();

        assert_eq!(candidate.base, base);
        assert_eq!(candidate.inputs, vec![input]);
        assert_eq!(candidate.tree, tree);
        assert_eq!(
            repo.commit_tree_id(&candidate.commit).unwrap(),
            candidate.tree
        );
        assert_eq!(
            repo.first_parent(&candidate.commit).unwrap(),
            candidate.base
        );
        assert_eq!(
            repo.commit_message(&candidate.commit).unwrap(),
            "test verification candidate"
        );
    }
}

#[cfg(test)]
mod owned_merge_history_tests {
    use super::*;
    use std::path::PathBuf;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = std::process::Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        let output = command
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_SYSTEM", root.join("missing-system-gitconfig"))
            .env("GIT_CONFIG_GLOBAL", root.join("missing-global-gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_AUTHOR_NAME", "History Test")
            .env("GIT_AUTHOR_EMAIL", "history@example.invalid")
            .env("GIT_COMMITTER_NAME", "History Test")
            .env("GIT_COMMITTER_EMAIL", "history@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn edit(root: &Path, file: &str, content: &str) {
        std::fs::write(root.join(file), content).unwrap();
        git(root, &["add", file]);
        git(root, &["commit", "-qm", file]);
    }

    /// Submit one adopted worktree and return the outcome with how many times
    /// each span ran.
    fn submit_counting_spans(
        commit_a_change: bool,
    ) -> (SubmitOutcome, std::collections::BTreeMap<String, u64>) {
        // The worktree sits beside the repository: a fresh broker refuses to
        // bind a worktree root that already exists inside it.
        let tmp = tempfile::tempdir().unwrap();
        let root = &tmp.path().join("repository");
        std::fs::create_dir(root).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        edit(root, "base.txt", "base\n");
        let mut broker = Broker::open(root).unwrap();
        let worktree = tmp.path().join("landed");
        git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/landed",
                worktree.to_str().unwrap(),
            ],
        );
        let session = broker.adopt(&worktree, None).unwrap();
        if commit_a_change {
            edit(&worktree, "work.txt", "work\n");
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        let outcome = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.submit(session.id).unwrap()
        };
        (outcome, recorder.totals().1)
    }

    #[test]
    fn a_submission_with_nothing_to_verify_skips_the_lease_audit() {
        let (outcome, spans) = submit_counting_spans(false);

        assert!(outcome.no_changes);
        assert!(!outcome.promoted);
        assert_eq!(outcome.entry.status, MergeStatus::Superseded);
        let details: serde_json::Value =
            serde_json::from_str(outcome.entry.details_json.as_deref().unwrap()).unwrap();
        assert_eq!(details["reason"], "submission produces no content change");
        assert!(outcome.verified_against.is_some());
        assert_eq!(spans.get("content_empty_fast_path"), Some(&1));
        assert_eq!(
            spans.get("lease_refresh"),
            None,
            "the lease audit ran for a submission that changes nothing: {spans:?}"
        );
    }

    #[test]
    fn a_submission_with_content_still_gets_the_lease_audit() {
        let (outcome, spans) = submit_counting_spans(true);

        assert!(!outcome.no_changes);
        assert_eq!(spans.get("content_empty_probe"), Some(&1));
        assert_eq!(spans.get("content_empty_fast_path"), None);
        assert!(
            spans.get("lease_refresh").is_some_and(|count| *count >= 1),
            "a submission with content skipped the lease audit: {spans:?}"
        );
    }

    fn fixture() -> (tempfile::TempDir, Broker, SubmissionPlan) {
        fixture_with_root_and_legacy_mode(None, false)
    }

    fn fixture_with_worktree_root(
        worktree_root: Option<PathBuf>,
    ) -> (tempfile::TempDir, Broker, SubmissionPlan) {
        fixture_with_root_and_legacy_mode(worktree_root, false)
    }

    fn fixture_with_legacy_binding() -> (tempfile::TempDir, Broker, SubmissionPlan) {
        fixture_with_root_and_legacy_mode(None, true)
    }

    fn fixture_with_root_and_legacy_mode(
        worktree_root: Option<PathBuf>,
        legacy_binding: bool,
    ) -> (tempfile::TempDir, Broker, SubmissionPlan) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        edit(root, "base.txt", "base\n");
        let base = git(root, &["rev-parse", "HEAD"]);
        if legacy_binding {
            // Opening an existing broker database through the ordinary schema
            // path creates the valid legacy-unbound state used for refusal.
            let database_path = crate::broker_db_path(root).unwrap();
            drop(crate::BrokerStore::open(&database_path).unwrap());
        }
        let mut broker = match worktree_root {
            Some(worktree_root) => Broker::open_with_options(
                root,
                crate::BrokerOpenOptions::default().with_worktree_root(worktree_root),
            )
            .unwrap(),
            None => Broker::open(root).unwrap(),
        };
        let source = root.join(".aethyme/worktrees/source");
        git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/source",
                source.to_str().unwrap(),
            ],
        );
        let session = broker.adopt(&source, None).unwrap();
        git(&source, &["branch", "side"]);
        edit(&source, "left.txt", "left\n");
        git(&source, &["checkout", "-q", "side"]);
        edit(&source, "right.txt", "right\n");
        git(&source, &["checkout", "-q", "agent/source"]);
        git(
            &source,
            &["merge", "-q", "--no-ff", "side", "-m", "owned merge"],
        );
        let head = git(&source, &["rev-parse", "HEAD"]);
        let plan = broker
            .build_submission_plan(&session, &head, &base)
            .unwrap();
        assert!(broker.can_preserve_owned_merge_history(&plan).unwrap());
        (tmp, broker, plan)
    }

    #[test]
    fn submit_binds_a_fresh_root_after_preflight_before_queueing() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let root_owner = tempfile::tempdir().unwrap();
        let worktree_root = root_owner.path().join("managed-worktrees");
        let (tmp, mut broker, plan) = fixture_with_worktree_root(Some(worktree_root.clone()));
        let root = tmp.path().canonicalize().unwrap();
        let session_id = plan.session_id;
        let expected_head = plan.session_head.clone();
        let fresh_unbound =
            crate::store::repository_binding::RepositoryWorktreeBindingState::FreshUnbound;
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            fresh_unbound
        );

        let observer_root = root.clone();
        let lifecycle_repository_root = root.clone();
        let observer_worktree_root = worktree_root.clone();
        let preflight_observed = Arc::new(AtomicBool::new(false));
        let preflight_observed_by_hook = Arc::clone(&preflight_observed);
        let lifecycle_observed = Arc::new(AtomicBool::new(false));
        let lifecycle_observed_by_hook = Arc::clone(&lifecycle_observed);
        let root_before_lifecycle_claim = worktree_root.clone();
        let preflight_before_lifecycle_claim = Arc::clone(&preflight_observed);
        broker.worktree_lifecycle_test_observer = Some(Arc::new(move |main_root| {
            assert_eq!(main_root, lifecycle_repository_root);
            assert!(
                preflight_before_lifecycle_claim.load(Ordering::SeqCst),
                "submit must finish refresh and preflight before claiming lifecycle"
            );
            assert!(
                !root_before_lifecycle_claim.exists(),
                "submit prepared its root before the lifecycle claim"
            );
            lifecycle_observed_by_hook.store(true, Ordering::SeqCst);
        }));
        broker.submission_plan_test_observer = Some(Arc::new(move |phase| {
            if phase == crate::broker::SubmissionPlanTestPhase::PreflightPlanReady {
                preflight_observed_by_hook.store(true, Ordering::SeqCst);
                // The non-root preflight has finished, but submit must not
                // reserve or bind a root until its final checkout check passes.
                let mut observer = Broker::open_with_options(
                    &observer_root,
                    crate::BrokerOpenOptions::default()
                        .with_worktree_root(observer_worktree_root.clone()),
                )
                .unwrap();
                assert_eq!(
                    observer
                        .store()
                        .repository_worktree_binding()
                        .unwrap()
                        .state,
                    fresh_unbound
                );
                assert!(observer.store().merge_queue().unwrap().is_empty());
            }
        }));

        let outcome = broker
            .submit_with_policy(session_id, crate::gates::CachePolicy::Bypass)
            .unwrap();

        assert!(
            preflight_observed.load(Ordering::SeqCst),
            "submit must reach the preflight boundary"
        );
        assert!(
            lifecycle_observed.load(Ordering::SeqCst),
            "fresh root preparation must claim the repository lifecycle lock"
        );
        assert_eq!(outcome.entry.session_id, session_id);
        assert_eq!(outcome.entry.head_commit, expected_head);
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            crate::store::repository_binding::RepositoryWorktreeBindingState::Bound
        );
        assert!(
            broker
                .store()
                .merge_queue()
                .unwrap()
                .iter()
                .any(|entry| entry.id == outcome.entry.id)
        );
    }

    #[test]
    fn submit_refuses_legacy_unbound_before_planning_or_queueing() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let (_tmp, mut broker, plan) = fixture_with_legacy_binding();
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            crate::store::repository_binding::RepositoryWorktreeBindingState::LegacyUnbound
        );
        let preflight_observed = Arc::new(AtomicBool::new(false));
        let preflight_observed_by_hook = Arc::clone(&preflight_observed);
        broker.submission_plan_test_observer = Some(Arc::new(move |phase| {
            if phase == crate::broker::SubmissionPlanTestPhase::PreflightPlanReady {
                preflight_observed_by_hook.store(true, Ordering::SeqCst);
            }
        }));

        let result = broker.submit_with_policy(plan.session_id, crate::gates::CachePolicy::Bypass);

        assert!(matches!(
            result,
            Err(BrokerOpError::WorktreeRootUnavailable { .. })
        ));
        assert!(
            !preflight_observed.load(Ordering::SeqCst),
            "legacy-unbound submit must refuse before planning"
        );
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            crate::store::repository_binding::RepositoryWorktreeBindingState::LegacyUnbound
        );
        assert!(broker.store().merge_queue().unwrap().is_empty());
    }

    #[test]
    fn rejected_expected_head_does_not_bind_a_fresh_worktree_root() {
        let (_tmp, mut broker, plan) = fixture();
        let wrong_head = format!("{}-moved", plan.session_head);

        let error = broker
            .submit_expecting_head(
                plan.session_id,
                crate::gates::CachePolicy::Bypass,
                &wrong_head,
            )
            .unwrap_err();

        assert!(matches!(error, BrokerOpError::CapturedHeadMoved { .. }));
        assert_eq!(
            broker.store().repository_worktree_binding().unwrap().state,
            crate::store::repository_binding::RepositoryWorktreeBindingState::FreshUnbound
        );
        assert!(broker.store().merge_queue().unwrap().is_empty());
    }

    #[test]
    fn prepared_submission_plan_rebuilds_after_base_or_session_inputs_move() {
        let (tmp, mut broker, original) = fixture();
        let root = tmp.path();
        let session = broker.store().session(original.session_id).unwrap();
        let entry = broker
            .store()
            .submit(
                session.id,
                &original.session_head,
                &original.integration_head,
            )
            .unwrap();
        let base = original.integration_head.clone();

        let unchanged = build_or_reuse_submission_plan(
            broker.repo_handle(),
            Some(PreparedSubmissionPlan::new(
                &session,
                &original.session_head,
                &base,
                original.clone(),
            )),
            &entry,
            &session,
            &original.session_head,
            &base,
            || panic!("unchanged inputs must reuse the preflight plan"),
        )
        .unwrap();
        assert_eq!(unchanged, original);

        for (label, changed_session, changed_head, changed_base) in [
            (
                "session id",
                {
                    let mut changed = session.clone();
                    changed.id += 1;
                    changed
                },
                original.session_head.clone(),
                base.clone(),
            ),
            (
                "accepted checkpoint",
                {
                    let mut changed = session.clone();
                    changed.accepted_session_head = Some("new accepted checkpoint".into());
                    changed
                },
                original.session_head.clone(),
                base.clone(),
            ),
            (
                "diff base",
                {
                    let mut changed = session.clone();
                    changed.diff_base = Some("new diff base".into());
                    changed
                },
                original.session_head.clone(),
                base.clone(),
            ),
            (
                "adoption base",
                {
                    let mut changed = session.clone();
                    changed.adoption_base = Some("new adoption base".into());
                    changed
                },
                original.session_head.clone(),
                base.clone(),
            ),
            (
                "session head",
                session.clone(),
                format!("{}-moved", original.session_head),
                base.clone(),
            ),
            (
                "integration base",
                session.clone(),
                original.session_head.clone(),
                format!("{}-moved", base),
            ),
        ] {
            let build_calls = std::cell::Cell::new(0);
            let rebuilt = build_or_reuse_submission_plan(
                broker.repo_handle(),
                Some(PreparedSubmissionPlan::new(
                    &session,
                    &original.session_head,
                    &base,
                    original.clone(),
                )),
                &entry,
                &changed_session,
                &changed_head,
                &changed_base,
                || {
                    build_calls.set(build_calls.get() + 1);
                    Ok(original.clone())
                },
            )
            .unwrap();
            assert_eq!(build_calls.get(), 1, "{label} changes require a fresh plan");
            assert_eq!(rebuilt, original);
        }

        // Move the actual integration ref after the cached plan was prepared.
        // The caller's freshly resolved base must therefore take the builder
        // path and produce provenance bound to that new commit.
        git(root, &["switch", "-q", "main"]);
        edit(root, "fresh-integration-base.txt", "fresh base\n");
        let moved_base = git(root, &["rev-parse", "HEAD"]);
        git(
            root,
            &["update-ref", "refs/heads/aethyme/integration", &moved_base],
        );
        assert_eq!(
            broker
                .repo_handle()
                .resolve_ref("refs/heads/aethyme/integration")
                .as_deref(),
            Some(moved_base.as_str())
        );
        let build_calls = std::cell::Cell::new(0);
        let rebuilt = build_or_reuse_submission_plan(
            broker.repo_handle(),
            Some(PreparedSubmissionPlan::new(
                &session,
                &original.session_head,
                &base,
                original.clone(),
            )),
            &entry,
            &session,
            &entry.head_commit,
            &moved_base,
            || {
                build_calls.set(build_calls.get() + 1);
                broker.build_submission_plan(&session, &entry.head_commit, &moved_base)
            },
        )
        .unwrap();
        assert_eq!(build_calls.get(), 1);
        assert_eq!(rebuilt.integration_head, moved_base);
    }

    #[test]
    fn prepared_submission_plan_rebuilds_when_git_history_view_is_overridden() {
        let (tmp, mut broker, original) = fixture();
        let root = tmp.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let session = broker.store().session(original.session_id).unwrap();
        let base = original.integration_head.clone();
        let entry = broker
            .store()
            .submit(session.id, &original.session_head, &base)
            .unwrap();
        assert!(
            broker
                .repo_handle()
                .has_complete_unmodified_history()
                .unwrap(),
            "fixture starts with the ordinary Git history view"
        );
        assert!(
            capture_submission_plan_history_view(&root, broker.repo_handle(), broker.store_ref())
                .is_some(),
            "a complete history with canonical origin should allow plan reuse"
        );

        // Replace the pinned base with a same-tree root commit. The plan's
        // object IDs remain unchanged, but Git now exposes a different graph.
        let replacement = broker
            .repo_handle()
            .commit_tree(
                &broker.repo_handle().commit_tree_id(&base).unwrap(),
                &[],
                "same-tree history-view replacement",
                &crate::attribution::Attribution::broker_only(),
            )
            .unwrap();
        git(&root, &["replace", &base, &replacement]);
        assert!(
            !broker
                .repo_handle()
                .has_complete_unmodified_history()
                .unwrap()
        );
        assert!(
            capture_submission_plan_history_view(&root, broker.repo_handle(), broker.store_ref())
                .is_none(),
            "a persistent replacement ref must disable the reuse lease"
        );

        let build_calls = std::cell::Cell::new(0);
        let rebuilt = build_or_reuse_submission_plan(
            broker.repo_handle(),
            Some(PreparedSubmissionPlan::new(
                &session,
                &original.session_head,
                &base,
                original.clone(),
            )),
            &entry,
            &session,
            &entry.head_commit,
            &base,
            || {
                build_calls.set(build_calls.get() + 1);
                Ok(original.clone())
            },
        )
        .unwrap();

        assert_eq!(
            build_calls.get(),
            1,
            "history overrides require a fresh plan"
        );
        assert_eq!(rebuilt, original);
    }

    /// Whether the exclusive (repository-wide) lanes are taken: what a wide
    /// writer such as `git replace` would wait on.
    fn try_reuse_lock_is_busy(root: &Path, repo: &GitRepo) -> Result<bool, String> {
        match crate::operations::try_acquire_local_repository_write_lock(root, repo) {
            Ok(None) => Ok(true),
            Ok(Some((_repository, lock))) => {
                drop(lock);
                Ok(false)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    /// Whether another session's push, commit or fetch would get its lanes
    /// now without waiting: the wide-intent locks passed shared, then the
    /// common-directory and repository lanes shared, as a narrow writer takes
    /// them.
    fn narrow_writer_lanes_are_free(root: &Path, repo: &GitRepo) -> Result<bool, String> {
        match crate::operations::try_acquire_local_repository_read_lanes(root, repo) {
            Ok(Some((_repository, lanes))) => {
                drop(lanes);
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    }

    fn join_before<T>(
        handle: std::thread::JoinHandle<T>,
        timeout: std::time::Duration,
        worker: &str,
    ) -> Result<T, String> {
        let deadline = std::time::Instant::now() + timeout;
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !handle.is_finished() {
            return Err(format!(
                "{worker} thread did not finish before its deadline"
            ));
        }
        handle
            .join()
            .map_err(|_| format!("{worker} thread panicked"))
    }

    /// What one paused submit produced: its outcome, the phase counts its
    /// thread recorded, and every failure the test observed.
    struct PausedSubmit {
        outcome: Option<SubmitOutcome>,
        error: Option<BrokerOpError>,
        phases: Vec<crate::broker::SubmissionPlanTestPhase>,
        counts: std::collections::BTreeMap<String, u64>,
        failures: Vec<String>,
    }

    impl PausedSubmit {
        /// The failures, plus one if submit did not succeed.
        fn failures_requiring_success(&self) -> Vec<String> {
            let mut failures = self.failures.clone();
            if let Some(error) = &self.error {
                failures.push(format!("submit failed: {error}"));
            }
            failures
        }
    }

    /// Run `submit` on its own thread, pausing at each submission-plan phase
    /// until `at_phase` (run on the test thread) returns. Phase telemetry is
    /// recorded on the submit thread, where submit runs its Git calls.
    fn submit_pausing_at_plan_phases(
        mut submit_broker: Broker,
        session_id: i64,
        owner: std::sync::Arc<tempfile::TempDir>,
        mut at_phase: impl FnMut(crate::broker::SubmissionPlanTestPhase, &mut Vec<String>),
    ) -> PausedSubmit {
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::Duration;

        let (phase_sender, phase_receiver) = mpsc::channel();
        let (resume_sender, resume_receiver) = mpsc::channel::<()>();
        let resume_receiver = Arc::new(Mutex::new(resume_receiver));
        submit_broker.submission_plan_test_observer = Some(Arc::new(move |phase| {
            let _ = phase_sender.send(phase);
            if let Ok(receiver) = resume_receiver.lock() {
                let _ = receiver.recv_timeout(Duration::from_secs(8));
            }
        }));
        let submit = std::thread::Builder::new()
            .name("paused-submit-test".into())
            .spawn(move || {
                let _owner = owner;
                let recorder = crate::phase_telemetry::Recorder::default();
                let outcome = {
                    let _installed = crate::phase_telemetry::install(recorder.clone());
                    submit_broker.submit_with_policy(session_id, crate::gates::CachePolicy::Bypass)
                };
                (outcome, recorder.totals().1)
            })
            .unwrap();

        let mut failures = Vec::new();
        let mut phases = Vec::new();
        let started = std::time::Instant::now();
        loop {
            match phase_receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(phase) => {
                    phases.push(phase);
                    at_phase(phase, &mut failures);
                    let _ = resume_sender.send(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if submit.is_finished() {
                        break;
                    }
                    if started.elapsed() > Duration::from_secs(60) {
                        failures.push(format!("submit did not finish; phases seen: {phases:?}"));
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // Release any phase callback the test failed to observe before
        // joining, so a failure path never leaves the submit thread paused.
        for _ in 0..3 {
            let _ = resume_sender.send(());
        }
        let (outcome, error, counts) = match join_before(submit, Duration::from_secs(30), "submit")
        {
            Ok((Ok(outcome), counts)) => (Some(outcome), None, counts),
            Ok((Err(error), counts)) => (None, Some(error), counts),
            Err(error) => {
                failures.push(error);
                (None, None, Default::default())
            }
        };
        PausedSubmit {
            outcome,
            error,
            phases,
            counts,
            failures,
        }
    }

    /// The defect this guards: submit held the common-directory and
    /// repository lanes exclusively from planning through both merge replays
    /// and base-tree capture (minutes on a busy repository), so every other
    /// session's push, commit and fetch waited behind it and timed out with
    /// `local_git_lane_unavailable`. Now no lane is held across that work:
    /// at every pause point another session's Git write gets its lanes at
    /// once, and so would a repository-wide writer.
    #[test]
    fn other_sessions_git_writes_do_not_wait_while_submit_plans_and_replays() {
        let managed_root_owner = tempfile::tempdir().unwrap();
        let managed_root = managed_root_owner.path().join("worktrees");
        let (tmp, submit_broker, plan) = fixture_with_worktree_root(Some(managed_root));
        let owner = std::sync::Arc::new(tmp);
        let root = owner.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let checkout = GitRepo::discover(&root).unwrap();

        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            plan.session_id,
            std::sync::Arc::clone(&owner),
            |phase, failures| {
                match narrow_writer_lanes_are_free(&root, &checkout) {
                    Ok(true) => {}
                    Ok(false) => failures.push(format!(
                        "another session's push would wait behind submit at {phase:?}"
                    )),
                    Err(error) => failures.push(format!("could not probe lanes: {error}")),
                }
                match try_reuse_lock_is_busy(&root, &checkout) {
                    Ok(false) => {}
                    Ok(true) => {
                        failures.push(format!("submit held the exclusive Git lanes at {phase:?}"))
                    }
                    Err(error) => failures.push(format!("could not probe lanes: {error}")),
                }
            },
        );
        let mut failures = paused.failures_requiring_success();
        if paused.counts.get(PLAN_REUSE_REUSED) != Some(&1) {
            failures.push(format!(
                "an undisturbed submit should reuse its plan once: {:?}",
                paused.counts
            ));
        }
        // One reading before planning; one proof before reuse and one after
        // the replay and base-tree capture.
        for (key, expected) in [
            (PLAN_REUSE_SNAPSHOT_HOLD, 1),
            (PLAN_REUSE_VALIDATE_HOLD, 2),
            (REPLAY_VIEW_VALIDATED, 1),
        ] {
            if paused.counts.get(key) != Some(&expected) {
                failures.push(format!(
                    "{key} was not recorded {expected} time(s): {:?}",
                    paused.counts
                ));
            }
        }
        use crate::broker::SubmissionPlanTestPhase as Phase;
        if paused.phases
            != [
                Phase::PreflightPlanReady,
                Phase::ConsumerStarting,
                Phase::ConsumerViewChecked,
                Phase::BaseTreeCaptured,
            ]
        {
            failures.push(format!("unexpected phases: {:?}", paused.phases));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// A repository-wide write that runs and settles while submit plans --
    /// here one that leaves the plain history view behind it, which a
    /// history check alone cannot see -- makes submit build its plan again
    /// rather than reuse one built while that writer may have changed the
    /// view.
    #[test]
    fn a_repository_wide_write_during_planning_rebuilds_the_plan() {
        use crate::{
            NewCoordinatedOperation, OperationEffect, OperationIdentityProvenance,
            OperationProvider, OperationStatus,
        };

        let managed_root_owner = tempfile::tempdir().unwrap();
        let managed_root = managed_root_owner.path().join("worktrees");
        let (tmp, submit_broker, plan) = fixture_with_worktree_root(Some(managed_root));
        let owner = std::sync::Arc::new(tmp);
        let root = owner.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let checkout = GitRepo::discover(&root).unwrap();
        let repository = checkout
            .resolve_remote_target("origin", None)
            .unwrap()
            .coordination_key;
        let session_id = plan.session_id;
        let mut writer_broker = Broker::open(&root).unwrap();

        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            session_id,
            std::sync::Arc::clone(&owner),
            |phase, failures| {
                if phase != crate::broker::SubmissionPlanTestPhase::PreflightPlanReady {
                    return;
                }
                let seeded = writer_broker
                    .store()
                    .create_coordinated_operation(&NewCoordinatedOperation {
                        session_id,
                        provider: OperationProvider::Git,
                        repository: repository.clone(),
                        scope: "repository".into(),
                        effect: OperationEffect::Write,
                        authorization_reason: Some("a wide writer during planning".into()),
                        command_json: r#"["replace","old","new"]"#.into(),
                        pid: i64::from(std::process::id()),
                        host_operation_id: None,
                        identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
                    })
                    .and_then(|operation| {
                        writer_broker.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::Running,
                            None,
                            None,
                        )
                    })
                    .and_then(|operation| {
                        writer_broker.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::Succeeded,
                            Some(0),
                            None,
                        )
                    });
                if let Err(error) = seeded {
                    failures.push(format!("could not journal the wide writer: {error}"));
                }
            },
        );
        let mut failures = paused.failures_requiring_success();
        if paused.counts.get(PLAN_REUSE_INVALIDATED) != Some(&1)
            || paused.counts.contains_key(PLAN_REUSE_REUSED)
        {
            failures.push(format!(
                "a wide write during planning must rebuild the plan: {:?}",
                paused.counts
            ));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The default branch moving while submit plans (now possible: a fetch
    /// no longer waits for submit) is detected where the plan is consumed:
    /// the plan is built again against the new base and the submission is
    /// verified against it, never against the base it was first planned on.
    #[test]
    fn a_default_branch_move_during_planning_verifies_against_the_new_base() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repository");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        edit(&root, "base.txt", "base\n");
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let mut submit_broker = Broker::open(&root).unwrap();
        let worktree = tmp.path().join("session");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/session",
                worktree.to_str().unwrap(),
            ],
        );
        let session = submit_broker.adopt(&worktree, None).unwrap();
        edit(&worktree, "work.txt", "work\n");
        let checkout = GitRepo::discover(&root).unwrap();
        let owner = std::sync::Arc::new(tmp);

        let mut moved_base = None;
        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            session.id,
            std::sync::Arc::clone(&owner),
            |phase, failures| {
                if phase != crate::broker::SubmissionPlanTestPhase::PreflightPlanReady {
                    return;
                }
                if narrow_writer_lanes_are_free(&root, &checkout) != Ok(true) {
                    failures.push("a default-branch fetch would wait behind submit".into());
                }
                edit(&root, "moved.txt", "moved\n");
                moved_base = Some(git(&root, &["rev-parse", "HEAD"]));
            },
        );
        let mut failures = paused.failures_requiring_success();
        let moved_base = moved_base.expect("the base moved during planning");
        match paused.outcome.as_ref() {
            Some(outcome) => {
                if outcome.submission_plan.integration_head != moved_base {
                    failures.push(format!(
                        "the plan was applied to a stale base {} instead of {moved_base}",
                        outcome.submission_plan.integration_head
                    ));
                }
                match outcome.verified_against.as_ref() {
                    Some(verified) if verified.commit == moved_base => {}
                    other => failures.push(format!(
                        "verified against {other:?}, not the moved base {moved_base}"
                    )),
                }
            }
            None => failures.push("submit produced no outcome".into()),
        }
        if paused.counts.get(PLAN_REUSE_INPUTS_MOVED) != Some(&1)
            || paused.counts.contains_key(PLAN_REUSE_REUSED)
        {
            failures.push(format!(
                "a moved base must rebuild the plan: {:?}",
                paused.counts
            ));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Journal a repository-wide Git write (`git replace`) on `repository`,
    /// moved through `statuses` after it is queued; returns its id.
    fn journal_wide_write(
        broker: &mut Broker,
        session_id: i64,
        repository: &str,
        statuses: &[(crate::OperationStatus, Option<i64>)],
    ) -> Result<i64, crate::BrokerError> {
        let operation =
            broker
                .store()
                .create_coordinated_operation(&crate::NewCoordinatedOperation {
                    session_id,
                    provider: crate::OperationProvider::Git,
                    repository: repository.to_owned(),
                    scope: "repository".into(),
                    effect: crate::OperationEffect::Write,
                    authorization_reason: Some("a wide writer during submit".into()),
                    command_json: r#"["replace","old","new"]"#.into(),
                    pid: i64::from(std::process::id()),
                    host_operation_id: None,
                    identity_provenance: crate::OperationIdentityProvenance::VerifiedCanonical,
                })?;
        for (status, exit_code) in statuses {
            broker.store().transition_coordinated_operation(
                operation.id,
                *status,
                *exit_code,
                None,
            )?;
        }
        Ok(operation.id)
    }

    /// A Running-then-Succeeded wide write, as one that ran to completion.
    const RAN_TO_COMPLETION: &[(crate::OperationStatus, Option<i64>)] = &[
        (crate::OperationStatus::Running, None),
        (crate::OperationStatus::Succeeded, Some(0)),
    ];

    /// A repository with a canonical origin and one session beside it whose
    /// branch adds `work.txt` to the base: (owner, root, broker, session id,
    /// session head, base commit, coordination key).
    fn linear_session_fixture() -> (
        std::sync::Arc<tempfile::TempDir>,
        PathBuf,
        Broker,
        i64,
        String,
        String,
        String,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repository");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        edit(&root, "base.txt", "base\n");
        let base = git(&root, &["rev-parse", "HEAD"]);
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let mut broker = Broker::open(&root).unwrap();
        let worktree = tmp.path().join("session");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/session",
                worktree.to_str().unwrap(),
            ],
        );
        let session = broker.adopt(&worktree, None).unwrap();
        edit(&worktree, "work.txt", "work\n");
        let head = git(&worktree, &["rev-parse", "HEAD"]);
        let repository = GitRepo::discover(&root)
            .unwrap()
            .resolve_remote_target("origin", None)
            .unwrap()
            .coordination_key;
        (
            std::sync::Arc::new(tmp),
            root,
            broker,
            session.id,
            head,
            base,
            repository,
        )
    }

    /// A same-parent replacement for `commit` that changes nothing: replayed
    /// under it, the session would look content-empty.
    fn empty_replacement(root: &Path, commit: &str, base: &str) -> String {
        let checkout = GitRepo::discover(root).unwrap();
        checkout
            .commit_tree(
                &checkout.commit_tree_id(base).unwrap(),
                &[base],
                "same-parent replacement that drops the session's change",
                &crate::attribution::Attribution::broker_only(),
            )
            .unwrap_or_else(|error| panic!("replacement for {commit}: {error}"))
    }

    /// Run a coordinated, journaled `git replace <commit> <replacement>`.
    fn coordinated_replace(
        broker: &mut Broker,
        session_id: i64,
        commit: &str,
        replacement: &str,
    ) -> Result<(), String> {
        let request = crate::CoordinatedCommand {
            session_id,
            provider: crate::OperationProvider::Git,
            repository: None,
            resolved_target: None,
            scope: None,
            declared_effect: Some(crate::OperationEffect::Write),
            destructive_confirmed: false,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some("change the history view during submit".into()),
            args: vec!["replace".into(), commit.into(), replacement.into()],
        };
        match broker.run_coordinated_operation_with_wait(request, crate::QueueWait::Seconds(8)) {
            Ok(report) if report.ok() => Ok(()),
            Ok(report) => Err(format!(
                "replace did not succeed: {:?}",
                report.operation.status
            )),
            Err(error) => Err(format!("replace failed: {error}")),
        }
    }

    /// The gap a single check before reuse left: a coordinated `git replace`
    /// that lands after that check but before the replay makes the replay
    /// read the replacement, so the candidate tree is not what the real
    /// commits produce (here the session would look content-empty). The check
    /// after the base-tree capture sees the write in the journal, and submit
    /// rebuilds and replays once more under a fresh, proven view: the
    /// candidate is the real commits' tree.
    #[test]
    fn a_replace_landing_before_the_replay_rebuilds_and_verifies_the_real_tree() {
        use crate::broker::SubmissionPlanTestPhase as Phase;

        let (owner, root, submit_broker, session_id, head, base, _repository) =
            linear_session_fixture();
        let replacement = empty_replacement(&root, &head, &base);
        let mut writer_broker = Broker::open(&root).unwrap();
        let replace_ref = format!("refs/replace/{head}");

        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            session_id,
            std::sync::Arc::clone(&owner),
            |phase, failures| match phase {
                Phase::ConsumerViewChecked => {
                    if let Err(error) =
                        coordinated_replace(&mut writer_broker, session_id, &head, &replacement)
                    {
                        failures.push(error);
                    }
                }
                // The replay has run under the replacement; restore the plain
                // view so the one rebuild can be proven.
                Phase::BaseTreeCaptured => {
                    if GitRepo::discover(&root)
                        .unwrap()
                        .resolve_ref(&replace_ref)
                        .is_none()
                    {
                        failures.push("the replacement was not in place for the replay".into());
                    }
                    git(&root, &["replace", "-d", &head]);
                }
                _ => {}
            },
        );
        let mut failures = paused.failures_requiring_success();
        match paused.outcome.as_ref() {
            Some(outcome) => {
                if outcome.no_changes
                    || outcome.submission_plan.merged_tree_paths != ["work.txt".to_string()]
                {
                    failures.push(format!(
                        "verified a replay made under the replacement: no_changes {}, paths {:?}",
                        outcome.no_changes, outcome.submission_plan.merged_tree_paths
                    ));
                }
            }
            None => failures.push("submit produced no outcome".into()),
        }
        if paused.counts.get(REPLAY_VIEW_REBUILT) != Some(&1)
            || paused.counts.contains_key(REPLAY_VIEW_VALIDATED)
        {
            failures.push(format!(
                "the replay under a changed view must be rebuilt once: {:?}",
                paused.counts
            ));
        }
        if !paused.phases.contains(&Phase::RebuildBaseTreeCaptured) {
            failures.push(format!("no rebuild ran: {:?}", paused.phases));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// When the history view changes again while the one rebuild runs,
    /// submit refuses with a retryable refusal that names the cause and
    /// verifies nothing; it never loops and never verifies an unproven replay.
    #[test]
    fn a_second_history_change_during_the_rebuild_refuses() {
        use crate::broker::SubmissionPlanTestPhase as Phase;

        let (owner, root, submit_broker, session_id, head, base, repository) =
            linear_session_fixture();
        let replacement = empty_replacement(&root, &head, &base);
        let mut writer_broker = Broker::open(&root).unwrap();

        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            session_id,
            std::sync::Arc::clone(&owner),
            |phase, failures| {
                let result = match phase {
                    Phase::ConsumerViewChecked => {
                        coordinated_replace(&mut writer_broker, session_id, &head, &replacement)
                    }
                    Phase::BaseTreeCaptured => {
                        git(&root, &["replace", "-d", &head]);
                        Ok(())
                    }
                    Phase::RebuildBaseTreeCaptured => journal_wide_write(
                        &mut writer_broker,
                        session_id,
                        &repository,
                        RAN_TO_COMPLETION,
                    )
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
                    _ => Ok(()),
                };
                if let Err(error) = result {
                    failures.push(error);
                }
            },
        );
        let mut failures = paused.failures.clone();
        match paused.error.as_ref() {
            Some(error @ BrokerOpError::SubmissionHistoryViewMoved { cause, .. }) => {
                if *cause != VIEW_WIDE_WRITE_RAN {
                    failures.push(format!("the refusal names the wrong cause: {error}"));
                }
                if crate::exit_status::for_broker_error(error) != crate::exit_status::REFUSED {
                    failures.push("the refusal is not the retryable exit".into());
                }
                if !error.to_string().contains("rerun `aethyme broker submit") {
                    failures.push(format!("the refusal does not say to rerun: {error}"));
                }
            }
            other => failures.push(format!(
                "a second change must refuse, not {other:?} / outcome {:?}",
                paused.outcome.as_ref().map(|outcome| outcome.entry.status)
            )),
        }
        if paused.counts.get(REPLAY_VIEW_REFUSED) != Some(&1)
            || paused.counts.contains_key(REPLAY_VIEW_REBUILT)
        {
            failures.push(format!("expected one refusal: {:?}", paused.counts));
        }
        if paused
            .phases
            .iter()
            .filter(|phase| **phase == Phase::RebuildBaseTreeCaptured)
            .count()
            != 1
        {
            failures.push(format!("expected exactly one rebuild: {:?}", paused.phases));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// A repository-wide write already queued when the view is read, which
    /// starts and finishes while submit plans, adds no journal row after the
    /// read's generation: only the queued-at-read check sees it. Submit must
    /// not reuse a plan built while it may have run.
    #[test]
    fn a_wide_write_queued_before_planning_that_runs_during_it_rebuilds_the_plan() {
        let managed_root_owner = tempfile::tempdir().unwrap();
        let managed_root = managed_root_owner.path().join("worktrees");
        let (tmp, submit_broker, plan) = fixture_with_worktree_root(Some(managed_root));
        let owner = std::sync::Arc::new(tmp);
        let root = owner.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let repository = GitRepo::discover(&root)
            .unwrap()
            .resolve_remote_target("origin", None)
            .unwrap()
            .coordination_key;
        let session_id = plan.session_id;
        let mut writer_broker = Broker::open(&root).unwrap();
        let queued = journal_wide_write(&mut writer_broker, session_id, &repository, &[]).unwrap();

        let paused = submit_pausing_at_plan_phases(
            submit_broker,
            session_id,
            std::sync::Arc::clone(&owner),
            |phase, failures| {
                if phase != crate::broker::SubmissionPlanTestPhase::PreflightPlanReady {
                    return;
                }
                for (status, exit_code) in RAN_TO_COMPLETION {
                    if let Err(error) = writer_broker
                        .store()
                        .transition_coordinated_operation(queued, *status, *exit_code, None)
                    {
                        failures.push(format!("could not run the queued writer: {error}"));
                    }
                }
            },
        );
        let mut failures = paused.failures_requiring_success();
        if paused.counts.get(PLAN_REUSE_INVALIDATED) != Some(&1)
            || paused.counts.contains_key(PLAN_REUSE_REUSED)
        {
            failures.push(format!(
                "a queued wide write that ran during planning must rebuild the plan: {:?}",
                paused.counts
            ));
        }
        if paused.counts.get(REPLAY_VIEW_VALIDATED) != Some(&1) {
            failures.push(format!(
                "the rebuilt replay was not proven: {:?}",
                paused.counts
            ));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn submission_plan_reuse_falls_back_without_canonical_origin_or_when_lock_is_busy() {
        let (tmp, broker, _plan) = fixture();
        let root = tmp.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let checkout = GitRepo::discover(&root).unwrap();
        let (repository, held) =
            crate::operations::try_acquire_local_repository_write_lock(&root, &checkout)
                .unwrap()
                .expect("fixture origin provides the canonical writer key");
        assert_eq!(repository, "github.com/example/repo");
        assert!(
            capture_submission_plan_history_view(&root, &checkout, broker.store_ref()).is_none(),
            "a busy coordinated writer must make optional plan reuse fall back"
        );
        drop(held);
        git(&root, &["remote", "remove", "origin"]);
        let checkout_without_origin = GitRepo::discover(&root).unwrap();
        assert!(
            capture_submission_plan_history_view(
                &root,
                &checkout_without_origin,
                broker.store_ref()
            )
            .is_none(),
            "without a canonical origin, submit must not guess a lock key"
        );
    }

    #[test]
    fn submission_plan_reuse_refuses_unresolved_repo_wide_writers_but_not_failed_rows() {
        use crate::{
            NewCoordinatedOperation, OperationEffect, OperationIdentityProvenance,
            OperationProvider, OperationStatus,
        };

        for status in [
            OperationStatus::Prepared,
            OperationStatus::Running,
            OperationStatus::OutcomeUnknown,
        ] {
            let (tmp, mut broker, plan) = fixture();
            let root = tmp.path().canonicalize().unwrap();
            git(
                &root,
                &["remote", "add", "origin", "git@github.com:example/repo.git"],
            );
            let checkout = GitRepo::discover(&root).unwrap();
            let repository = checkout
                .resolve_remote_target("origin", None)
                .unwrap()
                .coordination_key;
            let session_id = plan.session_id;
            let operation = broker
                .store()
                .create_coordinated_operation(&NewCoordinatedOperation {
                    session_id,
                    provider: OperationProvider::Git,
                    repository,
                    scope: "repository".into(),
                    effect: OperationEffect::Write,
                    authorization_reason: Some("seed an unresolved test writer".into()),
                    command_json: r#"["replace","old","new"]"#.into(),
                    pid: i64::from(std::process::id()),
                    host_operation_id: None,
                    identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
                })
                .unwrap();
            if status != OperationStatus::Prepared {
                broker
                    .store()
                    .transition_coordinated_operation(
                        operation.id,
                        OperationStatus::Running,
                        None,
                        None,
                    )
                    .unwrap();
            }
            if status == OperationStatus::OutcomeUnknown {
                broker
                    .store()
                    .transition_coordinated_operation(
                        operation.id,
                        OperationStatus::OutcomeUnknown,
                        None,
                        None,
                    )
                    .unwrap();
            }
            let snapshot =
                capture_submission_plan_history_view(&root, &checkout, broker.store_ref());
            if status == OperationStatus::Prepared {
                assert!(
                    snapshot.is_some(),
                    "a queued Prepared operation has not spawned a Git writer"
                );
            } else {
                assert!(
                    snapshot.is_none(),
                    "{status:?} repository-wide operation may have changed history"
                );
            }
        }

        let (tmp, mut broker, plan) = fixture();
        let root = tmp.path().canonicalize().unwrap();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:example/repo.git"],
        );
        let checkout = GitRepo::discover(&root).unwrap();
        let repository = checkout
            .resolve_remote_target("origin", None)
            .unwrap()
            .coordination_key;
        let operation = broker
            .store()
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: plan.session_id,
                provider: OperationProvider::Git,
                repository,
                scope: "repository".into(),
                effect: OperationEffect::Write,
                authorization_reason: Some("seed a terminal test writer".into()),
                command_json: r#"["replace","old","new"]"#.into(),
                pid: i64::from(std::process::id()),
                host_operation_id: None,
                identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
            })
            .unwrap();
        broker
            .store()
            .transition_coordinated_operation(operation.id, OperationStatus::Running, None, None)
            .unwrap();
        broker
            .store()
            .transition_coordinated_operation(operation.id, OperationStatus::Failed, Some(1), None)
            .unwrap();
        let snapshot = capture_submission_plan_history_view(&root, &checkout, broker.store_ref());
        assert!(
            snapshot.is_some(),
            "terminal Failed must not veto reuse forever"
        );
    }

    #[test]
    fn owned_merge_proof_requires_exact_complete_pending_history() {
        let (_tmp, broker, original) = fixture();
        let merge = original
            .commits
            .iter()
            .position(|c| c.parents.len() == 2)
            .unwrap();
        let mut cases = Vec::new();
        let mut plan = original.clone();
        plan.safe = false;
        cases.push(("unsafe", plan));
        let mut plan = original.clone();
        plan.recorded_baseline = None;
        cases.push(("missing boundary", plan));
        let mut plan = original.clone();
        plan.recorded_baseline = Some(original.session_head.clone());
        cases.push(("boundary outside integration", plan));
        let mut plan = original.clone();
        plan.commits[0].ownership = SubmissionCommitOwnership::InheritedFromRecordedBaseline;
        cases.push(("inherited side ancestor", plan));
        let mut plan = original.clone();
        plan.commits[0].integration_state =
            SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity;
        cases.push(("patch identity is not ancestry", plan));
        let mut plan = original.clone();
        plan.commits[merge].parents.reverse();
        cases.push(("ordered parent mismatch", plan));
        let mut plan = original.clone();
        plan.commits.remove(0);
        cases.push(("omitted ancestor", plan));
        let mut plan = original.clone();
        plan.commits.push(plan.commits[0].clone());
        cases.push(("duplicated provenance", plan));
        for (label, plan) in cases {
            assert!(
                !broker.can_preserve_owned_merge_history(&plan).unwrap(),
                "{label}"
            );
        }
        assert!(broker.can_preserve_owned_merge_history(&original).unwrap());
    }

    #[test]
    fn owned_merge_proof_refuses_shallow_replacement_and_grafted_history() {
        for control in ["shallow", "replace", "graft"] {
            let (tmp, broker, plan) = fixture();
            let root = tmp.path();
            match control {
                "shallow" => std::fs::write(
                    root.join(".git/shallow"),
                    format!("{}\n", plan.session_head),
                )
                .unwrap(),
                "replace" => {
                    // Even an unrelated replacement must disable this path;
                    // otherwise another ref could change the history view.
                    let unrelated = broker
                        .repo_handle()
                        .commit_tree(
                            &broker
                                .repo_handle()
                                .commit_tree_id(&plan.integration_head)
                                .unwrap(),
                            &[&plan.integration_head],
                            "unreachable history-view control",
                            &crate::attribution::Attribution::broker_only(),
                        )
                        .unwrap();
                    git(root, &["replace", &unrelated, &plan.integration_head]);
                }
                "graft" => std::fs::write(
                    root.join(".git/info/grafts"),
                    format!("{}\n", plan.session_head),
                )
                .unwrap(),
                _ => unreachable!(),
            }
            assert!(
                !broker.can_preserve_owned_merge_history(&plan).unwrap(),
                "{control}"
            );
        }
    }
}

#[cfg(test)]
mod submission_plan_empty_patch_tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        let output = command
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Empty Patch Test")
            .env("GIT_AUTHOR_EMAIL", "empty-patch@example.invalid")
            .env("GIT_COMMITTER_NAME", "Empty Patch Test")
            .env("GIT_COMMITTER_EMAIL", "empty-patch@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn patch_reuse_broker_options(storage_root: &Path) -> crate::BrokerOpenOptions {
        let host_state = storage_root.join("host-state");
        crate::BrokerOpenOptions::default()
            .with_host_state_dir(&host_state)
            .with_host_cache_dir(storage_root.join("host-cache"))
            .with_host_operation_database(host_state.join("host-operations.db"))
            .with_worktree_root(storage_root.join("worktrees"))
            .with_collaboration_state(storage_root.join("collaboration"))
            .with_preparation_cache_root(storage_root.join("preparation-cache"))
    }

    #[test]
    fn empty_and_no_patch_sessions_do_not_scan_integration_patch_history() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "gc.auto", "0"]);
        let base_file = root.join("base.txt");
        std::fs::write(&base_file, "base\n").unwrap();
        git(&root, &["add", "base.txt"]);
        git(&root, &["commit", "-qm", "base"]);
        let base = git(&root, &["rev-parse", "HEAD"]);

        let mut broker = Broker::open(&root).unwrap();
        let worktree = root.join(".aethyme/worktrees/empty-patch-probe");
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "agent/empty-patch-probe",
                &worktree_arg,
                &base,
            ],
        );
        let session = broker
            .adopt(&worktree, Some("empty patch id regression"))
            .unwrap();
        assert_eq!(session.diff_base.as_deref(), Some(base.as_str()));

        // Make the integration-only candidate's commit and tree readable, but
        // remove its loose content blob. Planning a session with no patch IDs
        // does not need the candidate diff; an unconditional integration patch
        // scan tries to read this blob and fails.
        let integration_file = root.join("integration-only.txt");
        std::fs::write(&integration_file, "integration only\n").unwrap();
        git(&root, &["add", "integration-only.txt"]);
        git(&root, &["commit", "-qm", "integration-only candidate"]);
        let integration_head = git(&root, &["rev-parse", "HEAD"]);
        let blob = git(
            &root,
            &[
                "rev-parse",
                &format!("{integration_head}:integration-only.txt"),
            ],
        );
        let common = GitRepo::discover(&root).unwrap().git_common_dir().unwrap();
        let blob_object = common.join("objects").join(&blob[..2]).join(&blob[2..]);
        assert!(
            blob_object.is_file(),
            "fixture blob should be loose at {}",
            blob_object.display()
        );
        std::fs::remove_file(blob_object).unwrap();

        let empty_plan = broker
            .build_submission_plan(&session, &base, &integration_head)
            .unwrap();
        assert!(empty_plan.safe);
        assert_eq!(empty_plan.recorded_baseline.as_deref(), Some(base.as_str()));
        assert_eq!(empty_plan.session_head, base);
        assert_eq!(empty_plan.integration_head, integration_head);
        assert!(empty_plan.commits.is_empty());
        assert!(empty_plan.warnings.is_empty());
        assert_eq!(
            serde_json::to_value(&empty_plan).unwrap()["commits"],
            serde_json::json!([])
        );

        // A session with a real commit but no first-parent diff has the same
        // empty patch-ID map and must retain its ordinary provenance fields.
        git(
            &worktree,
            &["commit", "--allow-empty", "-qm", "empty session marker"],
        );
        let no_patch_head = git(&worktree, &["rev-parse", "HEAD"]);
        let no_patch_plan = broker
            .build_submission_plan(&session, &no_patch_head, &integration_head)
            .unwrap();
        assert!(no_patch_plan.safe);
        assert_eq!(no_patch_plan.commits.len(), 1);
        let provenance = &no_patch_plan.commits[0];
        assert_eq!(provenance.commit, no_patch_head);
        assert_eq!(
            provenance.ownership,
            SubmissionCommitOwnership::SessionOwned
        );
        assert_eq!(
            provenance.integration_state,
            SubmissionIntegrationState::Pending
        );
        assert_eq!(provenance.patch_id, None);
        assert!(provenance.matching_integration_commits.is_empty());
        let provenance_json = serde_json::to_value(provenance).unwrap();
        assert!(provenance_json["patch_id"].is_null());
        assert_eq!(
            provenance_json["matching_integration_commits"],
            serde_json::json!([])
        );
    }

    #[test]
    fn exact_shared_candidates_reuse_patch_ids_and_unseen_candidates_are_scanned() {
        const ROOT: &str = "AETHYME_EXACT_PATCH_REUSE_TEST_ROOT";
        const MODE: &str = "AETHYME_EXACT_PATCH_REUSE_TEST_MODE";
        const SESSION_HEAD: &str = "AETHYME_EXACT_PATCH_REUSE_SESSION_HEAD";
        const INTEGRATION_HEAD: &str = "AETHYME_EXACT_PATCH_REUSE_INTEGRATION_HEAD";
        const SESSION_ID: &str = "AETHYME_EXACT_PATCH_REUSE_SESSION_ID";
        const EXPECTED_MATCHES: &str = "AETHYME_EXACT_PATCH_REUSE_EXPECTED_MATCHES";
        const STORAGE_ROOT: &str = "AETHYME_EXACT_PATCH_REUSE_STORAGE_ROOT";
        const TEST: &str = "merge::submission_plan_empty_patch_tests::exact_shared_candidates_reuse_patch_ids_and_unseen_candidates_are_scanned";

        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            let mode = std::env::var(MODE).unwrap();
            let session_head = std::env::var(SESSION_HEAD).unwrap();
            let integration_head = std::env::var(INTEGRATION_HEAD).unwrap();
            let session_id = std::env::var(SESSION_ID).unwrap().parse::<i64>().unwrap();
            let expected_matches: Vec<String> =
                serde_json::from_str(&std::env::var(EXPECTED_MATCHES).unwrap()).unwrap();
            let storage_root = PathBuf::from(std::env::var_os(STORAGE_ROOT).unwrap());
            let mut broker =
                Broker::open_with_options(&root, patch_reuse_broker_options(&storage_root))
                    .unwrap();
            let session = broker.store().session(session_id).unwrap();
            let plan = broker
                .build_submission_plan(&session, &session_head, &integration_head)
                .unwrap();

            assert!(plan.safe);
            assert_eq!(plan.commits.len(), 1);
            let provenance = &plan.commits[0];
            assert!(provenance.patch_id.is_some());
            assert_eq!(provenance.matching_integration_commits, expected_matches);
            if mode == "ancestry" || mode == "partial_overlap" {
                assert_eq!(
                    provenance.integration_state,
                    SubmissionIntegrationState::AlreadyIntegratedByAncestry
                );
            } else {
                assert_eq!(mode, "cherry_pick");
                assert_eq!(
                    provenance.integration_state,
                    SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity
                );
            }
            return;
        }

        for mode in ["ancestry", "cherry_pick", "partial_overlap"] {
            let repository_owner = tempfile::tempdir().unwrap();
            let root = repository_owner.path().join("repository");
            std::fs::create_dir(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let storage = crate::test_storage::TestStorage::new();
            std::fs::create_dir_all(storage.worktree_root()).unwrap();
            git(&root, &["init", "-q", "-b", "main"]);
            git(&root, &["config", "gc.auto", "0"]);
            std::fs::write(root.join("base.txt"), "base\n").unwrap();
            git(&root, &["add", "base.txt"]);
            git(&root, &["commit", "-qm", "base"]);
            let base = git(&root, &["rev-parse", "HEAD"]);

            let worktree = storage.worktree_root().join("patch-reuse-probe");
            let worktree_arg = worktree.to_string_lossy().into_owned();
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "agent/patch-reuse-probe",
                    &worktree_arg,
                    &base,
                ],
            );
            let mut setup_broker = storage.open(&root).unwrap();
            let session = setup_broker
                .adopt(&worktree, Some("exact patch identity reuse regression"))
                .unwrap();
            std::fs::write(worktree.join("session.txt"), "session patch\n").unwrap();
            git(&worktree, &["add", "session.txt"]);
            git(&worktree, &["commit", "-qm", "session patch"]);
            let session_head = git(&worktree, &["rev-parse", "HEAD"]);
            let (integration_head, expected_matches) = match mode {
                "ancestry" => (session_head.clone(), vec![session_head.clone()]),
                "cherry_pick" => {
                    git(&root, &["cherry-pick", "-x", &session_head]);
                    let integration_head = git(&root, &["rev-parse", "HEAD"]);
                    (integration_head.clone(), vec![integration_head])
                }
                "partial_overlap" => {
                    git(&root, &["merge", "--ff-only", &session_head]);
                    git(&root, &["revert", "--no-edit", &session_head]);
                    git(&root, &["cherry-pick", "-x", &session_head]);
                    let first_equivalent = git(&root, &["rev-parse", "HEAD"]);
                    git(&root, &["revert", "--no-edit", "HEAD"]);
                    git(&root, &["cherry-pick", "-x", &session_head]);
                    let second_equivalent = git(&root, &["rev-parse", "HEAD"]);
                    let integration_head = git(&root, &["rev-parse", "HEAD"]);
                    (
                        integration_head,
                        vec![session_head.clone(), first_equivalent, second_equivalent],
                    )
                }
                _ => unreachable!("known patch reuse fixture mode"),
            };

            let trace = root.join("patch-reuse-trace.json");
            let mut child = Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", TEST, "--nocapture"]);
            for (key, _) in std::env::vars_os() {
                if key
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("GIT_")
                {
                    child.env_remove(key);
                }
            }
            child
                .env(ROOT, &root)
                .env(MODE, mode)
                .env(SESSION_HEAD, &session_head)
                .env(INTEGRATION_HEAD, &integration_head)
                .env(SESSION_ID, session.id.to_string())
                .env(
                    EXPECTED_MATCHES,
                    serde_json::to_string(&expected_matches).unwrap(),
                )
                .env(STORAGE_ROOT, storage.root())
                .env("AETHYME_WORKTREE_ROOT", storage.worktree_root())
                .env("AETHYME_HOST_STATE_DIR", storage.host_state_dir())
                .env("AETHYME_HOST_CACHE_DIR", storage.root().join("host-cache"))
                .env(
                    "AETHYME_PREPARATION_CACHE_ROOT",
                    storage.root().join("preparation-cache"),
                )
                .env(
                    "AETHYME_BROKER_OPEN_HOST_OPERATION_DB",
                    storage.host_state_dir().join("host-operations.db"),
                )
                .env(
                    "AETHYME_BROKER_OPEN_COLLABORATION_ROOT",
                    storage.root().join("collaboration"),
                )
                .env_remove("AETHYME_BROKER_DB")
                .env_remove("AETHYME_GATE_BROKER_DATABASES")
                .env_remove("AETHYME_BROKER_OPEN_HOST_STATE_EXPLICIT")
                .env_remove("AETHYME_BROKER_OPEN_WORKTREE_ROOT")
                .env_remove("AETHYME_BROKER_STORAGE_CONTEXT_V1")
                .env("GIT_TRACE2_EVENT", &trace)
                .current_dir(&root);
            let output = match crate::bounded_output::output_limited(
                &mut child,
                Duration::from_secs(30),
                1024 * 1024,
            )
            .unwrap()
            {
                crate::bounded_output::LimitedOutput::Completed(output) => output,
                crate::bounded_output::LimitedOutput::Deadline => {
                    panic!("patch reuse test child exceeded its 30-second budget ({mode})")
                }
                crate::bounded_output::LimitedOutput::OutputLimit => {
                    panic!("patch reuse test child exceeded its 1 MiB output cap ({mode})")
                }
            };
            assert!(
                output.status.success(),
                "mode={mode}\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );

            let events = std::fs::read_to_string(trace).unwrap();
            let (mut patch_logs, mut patch_id_processes, mut shape_queries, mut exclusive_walks) =
                (0, 0, 0, 0);
            for line in events.lines() {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                if event["event"] != "start" {
                    continue;
                }
                let Some(argv) = event["argv"].as_array() else {
                    continue;
                };
                let argv = argv
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>();
                if argv.windows(5).any(|args| {
                    args[0] == "rev-list"
                        && args[1] == "--reverse"
                        && args[2] == session_head.as_str()
                        && args[3] == "--not"
                        && args[4] == integration_head.as_str()
                }) {
                    exclusive_walks += 1;
                }
                if argv.contains(&"--diff-merges=first-parent") {
                    patch_logs += 1;
                }
                if argv.contains(&"patch-id") {
                    patch_id_processes += 1;
                }
                if argv.contains(&"--format=%H %T %P") {
                    shape_queries += 1;
                }
            }
            assert_eq!(
                exclusive_walks, 1,
                "one exclusive walk for captured heads in {mode}"
            );
            let expected_streams = if mode == "ancestry" { 1 } else { 2 };
            assert_eq!(patch_logs, expected_streams, "log streams for {mode}");
            assert_eq!(
                patch_id_processes, expected_streams,
                "patch-id processes for {mode}"
            );
            assert_eq!(shape_queries, expected_streams, "shape queries for {mode}");
        }
    }
}

#[cfg(test)]
mod session_baseline_tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.test")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn commit(dir: &Path, name: &str) -> String {
        std::fs::write(dir.join(name), name).unwrap();
        git(dir, &["add", name]);
        git(dir, &["commit", "-q", "-m", name]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn refs(upstream: Option<&str>, integration: Option<&str>) -> BaselineRefs {
        BaselineRefs {
            upstream: upstream.map(str::to_string),
            integration: integration.map(str::to_string),
        }
    }

    /// History shared by the cases below: `base` is on the default branch,
    /// `held` is integration's own commit on top of it (promoted work the
    /// default branch never received), and the checkout's HEAD is a session
    /// cut from `held` with one change of its own.
    struct Fixture {
        _tmp: tempfile::TempDir,
        repo: GitRepo,
        base: String,
        held: String,
    }

    fn session_cut_from_integration_ahead_of_upstream() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let base = commit(dir, "base");
        let held = commit(dir, "held");
        commit(dir, "mine");
        let repo = GitRepo::discover(dir).unwrap();
        Fixture {
            _tmp: tmp,
            repo,
            base,
            held,
        }
    }

    /// A repository lands work only through pull
    /// requests into the default branch, so whatever the session's branch
    /// carries beyond that branch is what its pull request will carry: one
    /// merge-base, and integration is not read at all.
    #[test]
    fn a_repository_measures_from_the_default_branch_in_one_git_call() {
        let fixture = session_cut_from_integration_ahead_of_upstream();
        let recorder = crate::phase_telemetry::Recorder::default();
        let baseline = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            session_baseline(
                &fixture.repo,
                &refs(Some(&fixture.base), Some(&fixture.held)),
            )
        };
        assert_eq!(baseline.as_deref(), Some(fixture.base.as_str()));
        assert_eq!(recorder.totals().1.get("subprocess_git"), Some(&1));
    }

    /// With no fetched default branch there is nothing else to measure from.
    #[test]
    fn without_a_default_branch_integration_is_the_baseline() {
        let fixture = session_cut_from_integration_ahead_of_upstream();
        let baseline = session_baseline(&fixture.repo, &refs(None, Some(&fixture.held)));
        assert_eq!(baseline.as_deref(), Some(fixture.held.as_str()));
        assert_eq!(session_baseline(&fixture.repo, &refs(None, None)), None);
    }

    /// A session rebased onto a newer default branch owns only what it added
    /// after the rebase.
    #[test]
    fn a_rebased_session_is_measured_from_where_it_now_sits() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        let started = commit(dir, "base");
        git(dir, &["checkout", "-q", "-b", "session"]);
        commit(dir, "mine");
        git(dir, &["checkout", "-q", "main"]);
        let landed = commit(dir, "landed");
        git(dir, &["checkout", "-q", "session"]);
        git(dir, &["rebase", "-q", "main"]);
        let repo = GitRepo::discover(dir).unwrap();

        let baseline = session_baseline(&repo, &refs(Some(&landed), Some(&started)));
        assert_eq!(baseline.as_deref(), Some(landed.as_str()));
    }

    /// Without a common ancestor in local history (past a shallow boundary,
    /// or unrelated history) there is no measurement, so callers use the
    /// session's recorded base rather than integration's.
    #[test]
    fn no_common_history_with_the_default_branch_leaves_the_recorded_base_to_callers() {
        let fixture = session_cut_from_integration_ahead_of_upstream();
        let dir = fixture.repo.root().to_path_buf();
        let empty_tree = git(&dir, &["hash-object", "-t", "tree", "-w", "/dev/null"]);
        let unrelated = git(&dir, &["commit-tree", &empty_tree, "-m", "unrelated"]);

        let baseline =
            session_baseline(&fixture.repo, &refs(Some(&unrelated), Some(&fixture.held)));
        assert_eq!(baseline, None);
    }

    fn point_origin_at(dir: &Path, commit: &str) {
        git(dir, &["update-ref", "refs/remotes/origin/main", commit]);
        git(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
    }

    #[test]
    fn resolving_reads_integration_only_where_the_baseline_can_use_it() {
        let fixture = session_cut_from_integration_ahead_of_upstream();
        let dir = fixture.repo.root().to_path_buf();
        git(&dir, &["branch", DEFAULT_INTEGRATION_BRANCH, &fixture.held]);

        // Verify-only (no configuration) without a remote: integration.
        let resolved = BaselineRefs::resolve(&fixture.repo, &dir);
        assert_eq!(resolved.upstream, None);
        assert_eq!(resolved.integration.as_deref(), Some(fixture.held.as_str()));

        // Verify-only with a fetched default branch: integration is not read.
        point_origin_at(&dir, &fixture.base);
        let resolved = BaselineRefs::resolve(&fixture.repo, &dir);
        assert_eq!(resolved.upstream.as_deref(), Some(fixture.base.as_str()));
        assert_eq!(resolved.integration, None);
    }
}

#[cfg(test)]
mod sync_merge_replay_tests {
    //! Session branches that merge the default branch into themselves ("sync
    //! merges") must replay to the tree a merge of the pull request would
    //! produce, and report a conflict only when that merge conflicts.
    use super::*;
    use std::path::PathBuf;

    const NINE_LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

    fn command(root: &Path, args: &[&str]) -> std::process::Output {
        let mut command = std::process::Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        command
            .args(args)
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_SYSTEM", root.join("missing-system-gitconfig"))
            .env("GIT_CONFIG_GLOBAL", root.join("missing-global-gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_AUTHOR_NAME", "Replay Test")
            .env("GIT_AUTHOR_EMAIL", "replay@example.invalid")
            .env("GIT_COMMITTER_NAME", "Replay Test")
            .env("GIT_COMMITTER_EMAIL", "replay@example.invalid")
            .output()
            .unwrap()
    }

    fn git(root: &Path, args: &[&str]) -> String {
        let output = command(root, args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        broker: Broker,
        root: PathBuf,
        work: PathBuf,
        session: crate::types::Session,
    }

    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().to_path_buf();
            git(&root, &["init", "-q", "-b", "main"]);
            std::fs::write(root.join("f.txt"), NINE_LINES).unwrap();
            std::fs::write(root.join("g.txt"), "g\n").unwrap();
            std::fs::write(root.join("h.txt"), "h\n").unwrap();
            git(&root, &["add", "f.txt", "g.txt", "h.txt"]);
            git(&root, &["commit", "-qm", "base"]);
            let mut broker = Broker::open(&root).unwrap();
            let work = root.join(".aethyme/worktrees/work");
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "agent/work",
                    work.to_str().unwrap(),
                ],
            );
            let session = broker.adopt(&work, None).unwrap();
            Self {
                _tmp: tmp,
                broker,
                root,
                work,
                session,
            }
        }

        /// Commit `content` as `file` on the default branch.
        fn integrate(&self, file: &str, content: &str) {
            commit_file(&self.root, file, content);
        }

        /// Commit `content` as `file` on the session branch.
        fn session_commit(&self, file: &str, content: &str) {
            commit_file(&self.work, file, content);
        }

        /// Merge the default branch into the session branch.
        fn sync(&self) {
            git(&self.work, &["merge", "-q", "--no-ff", "--no-edit", "main"]);
        }

        /// Merge the default branch into the session branch, resolving its
        /// conflict in `file` to `resolution`.
        fn sync_resolving(&self, file: &str, resolution: &str) {
            let output = command(&self.work, &["merge", "-q", "--no-ff", "--no-edit", "main"]);
            assert!(!output.status.success(), "the sync merge did not conflict");
            std::fs::write(self.work.join(file), resolution).unwrap();
            git(&self.work, &["add", file]);
            git(&self.work, &["commit", "-q", "--no-edit"]);
        }

        fn integration_head(&self) -> String {
            git(&self.root, &["rev-parse", "main"])
        }

        fn session_head(&self) -> String {
            git(&self.work, &["rev-parse", "HEAD"])
        }

        fn plan(&self) -> SubmissionPlan {
            let plan = self
                .broker
                .build_submission_plan(
                    &self.session,
                    &self.session_head(),
                    &self.integration_head(),
                )
                .unwrap();
            assert!(plan.safe, "{:?}", plan.warnings);
            assert!(
                !self.broker.can_preserve_owned_merge_history(&plan).unwrap(),
                "the fixture must exercise the replay, not history preservation"
            );
            plan
        }

        /// The tree a merge of the pull request (the session head into the
        /// integration head) produces, or `None` when that merge conflicts.
        fn pull_request_merge_tree(&self) -> Option<String> {
            let output = command(
                &self.root,
                &[
                    "merge-tree",
                    "--write-tree",
                    &self.integration_head(),
                    &self.session_head(),
                ],
            );
            match output.status.code() {
                Some(0) => Some(
                    String::from_utf8(output.stdout)
                        .unwrap()
                        .lines()
                        .next()
                        .unwrap()
                        .to_string(),
                ),
                Some(1) => None,
                _ => panic!(
                    "git merge-tree failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ),
            }
        }

        fn file_in(&self, tree: &str, file: &str) -> String {
            git(&self.root, &["show", &format!("{tree}:{file}")])
        }

        /// Replay the plan, assert it is clean and lands exactly what a merge
        /// of the pull request would, and return the replayed tree.
        fn assert_replays_like_the_pull_request_merge(&self) -> String {
            let expected = self
                .pull_request_merge_tree()
                .expect("the fixture's pull request merge must be clean");
            let replay = self.broker.replay_submission_plan(&self.plan()).unwrap();
            assert_eq!(
                replay.conflicts,
                Vec::<String>::new(),
                "a branch that merges cleanly reported replay conflicts"
            );
            assert!(replay.conflict_details.is_empty());
            assert_eq!(replay.history_parent, None);
            assert_eq!(
                replay.tree, expected,
                "the verified tree differs from what merging the pull request lands"
            );
            replay.tree
        }
    }

    fn commit_file(dir: &Path, file: &str, content: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-qm", file]);
    }

    fn with_line(line: usize, text: &str) -> String {
        replace_lines(&[(line, text)])
    }

    fn replace_lines(edits: &[(usize, &str)]) -> String {
        NINE_LINES
            .lines()
            .enumerate()
            .map(|(index, original)| {
                edits
                    .iter()
                    .find(|(line, _)| *line == index + 1)
                    .map_or(original, |(_, text)| *text)
                    .to_string()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn integration_edits_after_a_sync_merge_do_not_conflict_with_its_replay() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-session\n");
        // A sync usually brings several integration commits, so the merge's
        // first-parent patch matches none of them.
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        // The default branch then edits the lines the sync brought in again.
        fixture.integrate("f.txt", &with_line(2, "2-p2"));

        let recorder = crate::phase_telemetry::Recorder::default();
        let tree = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            fixture.assert_replays_like_the_pull_request_merge()
        };
        assert_eq!(fixture.file_in(&tree, "f.txt"), with_line(2, "2-p2").trim());
        assert_eq!(fixture.file_in(&tree, "g.txt"), "g-session");
        assert_eq!(
            recorder
                .totals()
                .1
                .get("submission_replay_sync_merge_three_way"),
            Some(&1)
        );
    }

    #[test]
    fn integration_reverting_synced_content_is_not_reintroduced_by_the_replay() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-session\n");
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        // The default branch reverts the synced edit; the session never
        // touched f.txt, so the reverted content must stay reverted.
        fixture.integrate("f.txt", NINE_LINES);

        let tree = fixture.assert_replays_like_the_pull_request_merge();
        assert_eq!(fixture.file_in(&tree, "f.txt"), NINE_LINES.trim());
    }

    #[test]
    fn a_sync_merge_resolution_is_kept_when_integration_moves_on() {
        let fixture = Fixture::new();
        fixture.session_commit("f.txt", &with_line(2, "2-session"));
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync_resolving("f.txt", &with_line(2, "2-resolved"));
        fixture.integrate("f.txt", &replace_lines(&[(2, "2-p1"), (8, "8-p2")]));

        let tree = fixture.assert_replays_like_the_pull_request_merge();
        assert_eq!(
            fixture.file_in(&tree, "f.txt"),
            replace_lines(&[(2, "2-resolved"), (8, "8-p2")]).trim()
        );
    }

    #[test]
    fn consecutive_sync_merges_and_later_work_replay_like_the_pull_request_merge() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-session\n");
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        fixture.session_commit("new.txt", "new\n");
        fixture.integrate("f.txt", &with_line(2, "2-p2"));
        fixture.integrate("h.txt", "h-p2\n");
        fixture.sync();
        fixture.session_commit("g.txt", "g-session-again\n");
        fixture.integrate("f.txt", &with_line(2, "2-p3"));

        let tree = fixture.assert_replays_like_the_pull_request_merge();
        assert_eq!(fixture.file_in(&tree, "f.txt"), with_line(2, "2-p3").trim());
        assert_eq!(fixture.file_in(&tree, "g.txt"), "g-session-again");
        assert_eq!(fixture.file_in(&tree, "new.txt"), "new");
    }

    #[test]
    fn a_session_edit_the_integration_later_changes_is_still_a_conflict() {
        let fixture = Fixture::new();
        fixture.session_commit("f.txt", &with_line(8, "8-session"));
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        fixture.integrate("f.txt", &replace_lines(&[(2, "2-p1"), (8, "8-p2")]));

        assert_eq!(fixture.pull_request_merge_tree(), None);
        let replay = fixture
            .broker
            .replay_submission_plan(&fixture.plan())
            .unwrap();
        assert_eq!(replay.conflicts, vec!["f.txt".to_string()]);
        assert_eq!(replay.conflict_details.len(), 1);
        let conflict = &replay.conflict_details[0];
        assert_eq!(conflict.path, "f.txt");
        assert_eq!(conflict.originating_commit, fixture.session_head());
        // Rebasing would flatten the sync merge and conflict again on
        // pre-sync commits; the recovery merges the integration head.
        let integration = fixture.integration_head();
        assert_eq!(
            conflict.commands,
            vec![
                format!("git fetch . {integration}"),
                format!("git merge {integration}"),
                format!("aethyme broker submit --session {}", fixture.session.id),
            ]
        );
        assert!(conflict.remediation.starts_with("merge integration "));
    }

    #[test]
    fn a_session_commit_integrated_inside_the_synced_commit_is_covered() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-session\n");
        fixture.session_commit("c.txt", "c\n");
        let promoted = fixture.session_head();
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        git(&fixture.root, &["cherry-pick", &promoted]);
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        fixture.integrate("f.txt", &with_line(2, "2-p2"));

        let plan = fixture.plan();
        let copy = plan.commits.iter().find(|c| c.commit == promoted).unwrap();
        assert_eq!(
            copy.integration_state,
            SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let tree = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            fixture.assert_replays_like_the_pull_request_merge()
        };
        assert_eq!(fixture.file_in(&tree, "c.txt"), "c");
        assert_eq!(fixture.file_in(&tree, "f.txt"), with_line(2, "2-p2").trim());
        assert_eq!(
            recorder
                .totals()
                .1
                .get("submission_replay_sync_merge_three_way"),
            Some(&1)
        );
    }

    #[test]
    fn a_session_commit_integrated_after_the_synced_commit_is_not_covered() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-session\n");
        fixture.session_commit("c.txt", "c\n");
        let promoted = fixture.session_head();
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        // The promoted copy lands after the synced commit, then integration
        // reverts it: the session's copy must not bring it back.
        git(&fixture.root, &["cherry-pick", &promoted]);
        git(&fixture.root, &["revert", "--no-edit", "HEAD"]);

        let plan = fixture.plan();
        let copy = plan.commits.iter().find(|c| c.commit == promoted).unwrap();
        assert_eq!(
            copy.integration_state,
            SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let replay = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            fixture.broker.replay_submission_plan(&plan).unwrap()
        };
        assert!(replay.conflicts.is_empty(), "{:?}", replay.conflicts);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("submission_replay_sync_merge_three_way"),
            None,
            "a sync merge whose session side reaches work integrated after it was covered"
        );
        let reverted = command(
            &fixture.root,
            &["cat-file", "-e", &format!("{}:c.txt", replay.tree)],
        );
        assert!(
            !reverted.status.success(),
            "the replay brought back work the integration reverted"
        );
        assert_eq!(fixture.file_in(&replay.tree, "g.txt"), "g-session");
        assert_eq!(
            fixture.file_in(&replay.tree, "f.txt"),
            with_line(2, "2-p1").trim()
        );
    }

    #[test]
    fn a_session_side_with_inherited_work_keeps_the_first_parent_replay() {
        let fixture = Fixture::new();
        fixture.session_commit("g.txt", "g-inherited\n");
        fixture.session_commit("new.txt", "owned\n");
        fixture.integrate("f.txt", &with_line(2, "2-p1"));
        fixture.integrate("h.txt", "h-p1\n");
        fixture.sync();
        fixture.integrate("i.txt", "i\n");

        let mut plan = fixture.plan();
        let inherited = git(&fixture.work, &["rev-parse", "HEAD~2"]);
        let entry = plan
            .commits
            .iter_mut()
            .find(|commit| commit.commit == inherited)
            .unwrap();
        entry.ownership = SubmissionCommitOwnership::InheritedFromRecordedBaseline;

        let replay = fixture.broker.replay_submission_plan(&plan).unwrap();
        assert!(replay.conflicts.is_empty(), "{:?}", replay.conflicts);
        assert_eq!(
            fixture.file_in(&replay.tree, "g.txt"),
            "g",
            "work the session does not own was imported by the sync merge replay"
        );
        assert_eq!(fixture.file_in(&replay.tree, "new.txt"), "owned");
        assert_eq!(fixture.file_in(&replay.tree, "h.txt"), "h-p1");
        assert_eq!(fixture.file_in(&replay.tree, "i.txt"), "i");
        assert_eq!(
            fixture.file_in(&replay.tree, "f.txt"),
            with_line(2, "2-p1").trim()
        );
    }
}
