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

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Bounds for the conflict report's integration-side history: the newest
/// first-parent commits read, the commits kept per path, and the Git budget.
/// The history is a hint, so running out of either yields a shorter list.
const CONFLICT_HISTORY_MAX_COMMITS: usize = 2_000;
const CONFLICT_HISTORY_PER_PATH: usize = 20;
const CONFLICT_HISTORY_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

use crate::broker::{Broker, BrokerOpError};
use crate::gates::GateRunOutcome;
use crate::git::GitRepo;
use crate::types::{MergeQueueEntry, MergeStatus, VerificationCandidate};

#[path = "merge_batch.rs"]
mod batch;
pub(crate) mod knowledge;
pub(crate) use batch::BatchRequest;
pub use batch::{BatchMember, QueuedBatchReceipt};

pub const DEFAULT_INTEGRATION_BRANCH: &str = "aethyme/integration";
pub const ACTION_REQUIRED_RELPATH: &str = ".aethyme/broker-action-required.md";
const PROMOTION_SUBJECT_MAX_CHARS: usize = 72;
const VERIFY_ONLY_FALLBACK_REASON: &str = "no fetched default branch to verify against; verified against the \
     integration branch instead (set the main checkout's upstream or fetch it)";

/// Materialize a typed candidate commit without invoking any gate or
/// verification policy. The caller supplies the replay result and provenance.
fn mint_verification_candidate(
    repo: &GitRepo,
    base: &str,
    inputs: Vec<String>,
    tree: &str,
    message: &str,
    attribution: &crate::attribution::Attribution,
    history_parent: Option<&str>,
) -> Result<VerificationCandidate, BrokerOpError> {
    // The optional second parent is the exact, fully owned source DAG. Keep
    // the verified integration base first, and preserve broker attribution
    // and contract decisions on the newly gated commit as on linear replay.
    let parents = match history_parent {
        Some(head) => vec![base, head],
        None => vec![base],
    };
    let commit = repo.commit_tree(tree, &parents, message, attribution)?;
    Ok(VerificationCandidate {
        base: base.to_string(),
        inputs,
        tree: tree.to_string(),
        commit,
    })
}

fn append_verification_contract(message: &mut String, pending_messages: &str) {
    if let Some(decision) = crate::contract_check::parse_contract_decision(pending_messages) {
        message.push_str("\n\nContract decision: ");
        message.push_str(decision.label());
        // The contract gate reads this commit, not the session's. Dropping
        // the justification made a justified `none` unpassable here.
        if let Some(reason) = crate::contract_check::parse_contract_justification(pending_messages)
        {
            message.push_str("\nContract justification: ");
            message.push_str(&reason);
        }
    }
}

pub(crate) fn require_session_checkout_identity(
    session: &crate::Session,
    checkout: &GitRepo,
    expected_head: Option<&str>,
) -> Result<String, BrokerOpError> {
    let actual_branch = checkout.current_branch()?;
    let actual_head = checkout.head_commit()?;
    // On the recorded branch the checkout's HEAD is that branch's tip, so
    // resolve the recorded ref only when they differ. This is the rule status
    // uses, and it keeps a session adopted on a detached checkout (recorded
    // branch `HEAD`, as routed reviews are) from failing `refs/heads/HEAD`.
    let recorded_branch_head = if actual_branch == session.branch {
        Some(actual_head.clone())
    } else {
        checkout.resolve_ref(&format!("refs/heads/{}", session.branch))
    };
    let branch_drifted = actual_branch != session.branch;
    if branch_drifted || expected_head.is_some_and(|expected| expected != actual_head) {
        return Err(BrokerOpError::SessionCheckoutDrift {
            session_id: session.id,
            recorded_branch: session.branch.clone().into_boxed_str(),
            actual_branch: actual_branch.into_boxed_str(),
            expected_head: expected_head.map(|head| head.to_string().into_boxed_str()),
            actual_head: actual_head.into_boxed_str(),
            recorded_branch_head: recorded_branch_head.map(String::into_boxed_str),
        });
    }
    Ok(actual_head)
}

fn promotion_subject(session_id: i64, task: Option<&str>) -> String {
    let prefix = format!("chore(broker): promote session {session_id} (");
    let suffix = ")";
    // A subject is one line: a multi-line task contributes its first line.
    let task = task
        .and_then(|task| task.lines().next())
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .unwrap_or("no task");
    let task_budget =
        PROMOTION_SUBJECT_MAX_CHARS.saturating_sub(prefix.chars().count() + suffix.chars().count());
    let task = if task.chars().count() <= task_budget {
        task.to_string()
    } else {
        // ASCII, so a hook that counts UTF-16 units sees the same length.
        let marker = "...";
        let visible_chars = task_budget.saturating_sub(marker.len());
        let shortened = task.chars().take(visible_chars).collect::<String>();
        format!("{}{marker}", shortened.trim_end())
    };

    format!("{prefix}{task}{suffix}")
}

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

fn invalid_promote_mode_warning(value: Option<&str>) -> String {
    let detail = value
        .map(|value| format!("unknown value `{value}`"))
        .unwrap_or_else(|| "expected a string".to_string());
    format!(
        "invalid [promote].mode ({detail}); local promotion was removed and the setting is \
         ignored. Delete it."
    )
}

impl PromoteConfig {
    /// Load `[promote]` with the same trust rule as the push policy.
    ///
    /// The configuration committed on the fetched default branch wins when it
    /// exists; the main checkout's working-tree file is the fallback. As fresh
    /// as the last fetch; never fetches.
    pub fn load(main_root: &Path) -> Self {
        Self::load_with_warning(main_root).0
    }

    pub(crate) fn load_with_warning(main_root: &Path) -> (Self, Option<String>) {
        match repository_config_checked(main_root) {
            Ok(Some((text, _))) => Self::from_text(Some(&text)),
            Ok(None) => Self::from_text(None),
            Err(error) => (
                Self {
                    branch: DEFAULT_INTEGRATION_BRANCH.to_string(),
                    ignored_promotion_setting: None,
                    ignored_break_glass_setting: None,
                },
                Some(format!(
                    "repository configuration is unresolved ({})",
                    error.code()
                )),
            ),
        }
    }

    pub(crate) fn from_text(text: Option<&str>) -> (Self, Option<String>) {
        let mut config = Self {
            branch: DEFAULT_INTEGRATION_BRANCH.to_string(),
            ignored_promotion_setting: None,
            ignored_break_glass_setting: None,
        };
        let mut warning = None;
        let Some(text) = text else {
            return (config, warning);
        };
        let value = match text.parse::<toml::Value>() {
            Ok(value) => value,
            Err(error) => {
                warning = Some(format!("repository configuration is invalid ({error})"));
                return (config, warning);
            }
        };
        if let Some(promote) = value.get("promote") {
            if let Some(branch) = promote.get("branch").and_then(|v| v.as_str()) {
                config.branch = branch.to_string();
            }
            if let Some(mode) = promote.get("mode") {
                match mode.as_str() {
                    Some(value @ ("auto" | "manual")) => {
                        config.ignored_promotion_setting = Some(format!("mode = \"{value}\""));
                    }
                    Some("verify-only" | "none" | "off") => {}
                    Some(value) => warning = Some(invalid_promote_mode_warning(Some(value))),
                    None => warning = Some(invalid_promote_mode_warning(None)),
                }
            }
            if config.ignored_promotion_setting.is_none()
                && promote
                    .get("promote_on_submit")
                    .and_then(toml::Value::as_bool)
                    == Some(true)
            {
                config.ignored_promotion_setting = Some("promote_on_submit = true".to_string());
            }
        }
        if let Some(value) = value
            .get("publication")
            .and_then(|publication| publication.get("allow_break_glass"))
        {
            config.ignored_break_glass_setting = Some(format!("allow_break_glass = {value}"));
        }
        (config, warning)
    }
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

impl BaselineRefs {
    pub(crate) fn resolve(repo: &GitRepo, main_root: &Path) -> Self {
        let upstream = repo.upstream_default().map(|(_, commit)| commit);
        let integration = if upstream.is_none() {
            let config = PromoteConfig::load(main_root);
            repo.resolve_ref(&format!("refs/heads/{}", config.branch))
        } else {
            None
        };
        Self {
            upstream,
            integration,
        }
    }
}

/// The commit a session's own changes start after.
///
/// Sessions start from the fetched default branch and their pull requests
/// merge there, so the session's merge-base with that branch is the answer,
/// one Git call. `None` when it has none locally (a shallow boundary, or
/// unrelated history); callers then use the session's recorded base.
///
/// Without a fetched default branch, the integration branch is the only local
/// base, and the session's merge-base with it is the answer.
pub(crate) fn session_baseline(checkout: &GitRepo, refs: &BaselineRefs) -> Option<String> {
    if let Some(upstream) = refs.upstream.as_deref() {
        return checkout.merge_base(upstream, "HEAD").ok();
    }
    checkout
        .merge_base(refs.integration.as_deref()?, "HEAD")
        .ok()
}

/// The repository's `.aethyme/config` (TOML or YAML, #1223) under the
/// broker's one trust rule: as committed on the fetched default branch when
/// that exists, else the main checkout's working-tree file. `[promote]` and
/// `[worktrees]` both read it. The text is TOML: a YAML file is validated and
/// rendered from the same value. An ambiguous or invalid file reads as absent
/// here; callers that must report it use [`repository_config_checked`].
pub(crate) fn repository_config_text(main_root: &Path) -> Option<String> {
    repository_config_with_source(main_root).map(|(text, _)| text)
}

/// [`repository_config_text`] and where it came from: `committed` (the
/// fetched default branch) or `working_copy` (the main checkout's file, used
/// when there is no fetched default branch or it does not hold the file).
pub(crate) fn repository_config_with_source(main_root: &Path) -> Option<(String, &'static str)> {
    repository_config_checked(main_root).ok().flatten()
}

/// [`repository_config_with_source`], keeping why the configuration could
/// not be resolved: two format twins, or YAML outside the strict subset.
pub(crate) fn repository_config_checked(
    main_root: &Path,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    crate::status_reads::configuration(main_root, || {
        repository_config_with_fallback(main_root, committed_config_text(main_root)?)
    })
}

fn repository_config_with_fallback(
    main_root: &Path,
    committed: Option<String>,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    if let Some(text) = committed {
        return Ok(Some((text, "committed")));
    }
    aethyme_config::read_config_text(&main_root.join(aethyme_config::CONFIG_DIR), "config")?
        .map(|text| {
            text.toml_text()
                .map(|toml| (toml.into_owned(), "working_copy"))
        })
        .transpose()
}

pub(crate) fn repository_config_from_default_observation(
    repo: &GitRepo,
    observation: &Result<Option<(String, String)>, crate::GitError>,
) -> Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError> {
    repository_config_with_fallback(
        repo.root(),
        committed_config_from_default(repo, observation)?,
    )
}

/// `.aethyme/config` as committed on the fetched default branch, if there
/// is one and it holds the file, as TOML text.
pub(crate) fn committed_repository_config_checked(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    let Some(text) = committed_config_text(main_root)? else {
        return Ok(None);
    };
    if let Err(error) = text.parse::<toml::Value>() {
        return Err(aethyme_config::ConfigSourceError::Invalid {
            path: main_root
                .join(aethyme_config::CONFIG_DIR)
                .join("config.toml"),
            location: None,
            key_path: None,
            code: "config_invalid_toml",
            message: format!("the committed configuration is not valid TOML: {error}"),
        });
    }
    Ok(Some(text))
}

fn committed_config_text(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    crate::status_reads::committed_configuration(main_root, || {
        committed_config_text_uncached(main_root)
    })
}

fn committed_config_text_uncached(
    main_root: &Path,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    // The caller already supplies the main checkout root. Reuse that path
    // without another discovery process; ref and content reads remain fresh
    // for each command-local observation.
    let repo = GitRepo::at_known_root(main_root);
    committed_config_from_default(&repo, &repo.upstream_default_checked())
}

fn committed_config_from_default(
    repo: &GitRepo,
    observation: &Result<Option<(String, String)>, crate::GitError>,
) -> Result<Option<String>, aethyme_config::ConfigSourceError> {
    let main_root = repo.root();
    let Some((_, commit)) =
        observation
            .as_ref()
            .map_err(|error| aethyme_config::ConfigSourceError::Read {
                path: main_root.join(aethyme_config::CONFIG_DIR).join("config"),
                message: format!("could not resolve the fetched default branch: {error}"),
            })?
    else {
        return Ok(None);
    };
    match repo.config_at_resolved_commit_checked(commit, "config") {
        Ok(Some(text)) => Ok(Some(text.toml_text()?.into_owned())),
        Ok(None) => Ok(None),
        Err(crate::GitError::Config(error)) => Err(*error),
        Err(error) => Err(aethyme_config::ConfigSourceError::Read {
            path: main_root.join(aethyme_config::CONFIG_DIR).join("config"),
            message: format!(
                "could not read configuration from the fetched default branch: {error}"
            ),
        }),
    }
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

/// Decide a submission from its gate outcomes. Graph integrity is advice and
/// never part of this verdict (#280).
///
/// A genuine failure always wins: deferral requires that *every* gate that
/// did not pass be a host fault, so it can never hide a real one.
fn gate_verdict(outcomes: &[crate::gates::GateRunOutcome]) -> GateVerdict {
    let mut not_passed = outcomes
        .iter()
        .filter(|o| o.status != crate::types::GateStatus::Pass)
        .peekable();
    if not_passed.peek().is_none() {
        GateVerdict::Passed
    } else if not_passed.all(crate::gates::GateRunOutcome::is_host_fault) {
        GateVerdict::Deferred
    } else {
        GateVerdict::Failed
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmissionGateVerification {
    pub status: SubmissionGateVerificationStatus,
    pub configured_gates: usize,
    pub selected_gates: usize,
    pub executed_gates: usize,
    pub cached_gates: usize,
}

impl SubmissionGateVerification {
    fn not_run() -> Self {
        Self {
            status: SubmissionGateVerificationStatus::NotRun,
            configured_gates: 0,
            selected_gates: 0,
            executed_gates: 0,
            cached_gates: 0,
        }
    }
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

impl IntegrationAheadOfLocalDefault {
    /// The command that resolves the leftover commits.
    pub(crate) fn reconcile_command(&self) -> String {
        format!(
            "aethyme broker advanced integration reconcile --upstream {} --dry-run",
            self.default_branch
        )
    }

    fn verification_base(&self) -> VerificationBase {
        VerificationBase {
            source: VERIFIED_AGAINST_LOCAL_DEFAULT,
            reference: self.default_branch.clone(),
            commit: self.default_commit.clone(),
            fallback_reason: Some(format!(
                "no fetched default branch, and {} holds {} {} {} lacks (left by local \
                 promotion before it was removed); verified against {}, the branch sessions \
                 are cut from, instead. Resolve the leftover commits with `{}`",
                self.branch,
                self.ahead,
                if self.ahead == 1 { "commit" } else { "commits" },
                self.default_branch,
                self.default_branch,
                self.reconcile_command(),
            )),
        }
    }
}

/// Whether a commit belongs to the session's recorded work boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionCommitOwnership {
    SessionOwned,
    InheritedFromRecordedBaseline,
    Ambiguous,
}

impl SubmissionCommitOwnership {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionOwned => "session_owned",
            Self::InheritedFromRecordedBaseline => "inherited_from_recorded_baseline",
            Self::Ambiguous => "ambiguous",
        }
    }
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

impl SubmissionPlanInputs {
    fn new(session: &crate::types::Session, session_head: &str, integration_head: &str) -> Self {
        Self {
            session_id: session.id,
            session_head: session_head.to_string(),
            integration_head: integration_head.to_string(),
            accepted_session_head: session.accepted_session_head.clone(),
            diff_base: session.diff_base.clone(),
            adoption_base: session.adoption_base.clone(),
        }
    }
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

impl PreparedSubmissionPlan {
    fn new(
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
        plan: SubmissionPlan,
    ) -> Self {
        Self {
            inputs: SubmissionPlanInputs::new(session, session_head, integration_head),
            plan,
        }
    }

    fn matches(
        &self,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
    ) -> bool {
        entry.session_id == self.inputs.session_id
            && entry.head_commit == self.inputs.session_head
            && entry.base_commit == self.inputs.integration_head
            && self.inputs == SubmissionPlanInputs::new(session, session_head, integration_head)
    }
}

fn build_or_reuse_submission_plan(
    repo: &GitRepo,
    prepared: Option<PreparedSubmissionPlan>,
    entry: &MergeQueueEntry,
    session: &crate::types::Session,
    session_head: &str,
    integration_head: &str,
    build: impl FnOnce() -> Result<SubmissionPlan, BrokerOpError>,
) -> Result<SubmissionPlan, BrokerOpError> {
    if let Some(prepared) = prepared
        && prepared.matches(entry, session, session_head, integration_head)
        // An incomplete or overridden Git history can change the graph view
        // without changing these object IDs. Reuse only in the ordinary,
        // complete history view, checked again after the preflight pass.
        && repo.has_complete_unmodified_history().unwrap_or(false)
    {
        return Ok(prepared.plan);
    }
    build()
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

/// Read the history view a submission plan or replay is about to run under,
/// holding the shared lanes only for this check.
fn read_submission_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    wait: std::time::Duration,
) -> HistoryViewRead<HistoryViewSnapshot> {
    let started = std::time::Instant::now();
    let snapshot = read_plain_history_view(main_root, repo, store, wait, |store, repository| {
        Ok(HistoryViewSnapshot {
            repository: repository.to_owned(),
            generation: store.latest_coordinated_operation_id(repository)?,
            pending: crate::operations::pending_repository_wide_writes(store, repository)?,
        })
    });
    crate::phase_telemetry::add(PLAN_REUSE_SNAPSHOT_HOLD, started.elapsed());
    snapshot
}

/// Read the history view before preflight planning. `None` gives the reuse
/// up: the consumer reads the view itself and builds the plan afresh.
fn capture_submission_plan_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
) -> Option<HistoryViewSnapshot> {
    match read_submission_history_view(main_root, repo, store, std::time::Duration::ZERO) {
        HistoryViewRead::Read(snapshot) => Some(snapshot),
        HistoryViewRead::NotApplicable(_) | HistoryViewRead::Unavailable(_) => {
            crate::phase_telemetry::add(PLAN_REUSE_UNAVAILABLE, std::time::Duration::ZERO);
            None
        }
    }
}

/// Whether the history view `snapshot` read is provably the view now: still
/// plain, and no repository-wide Git write queued after it or started since
/// one it saw queued. Holds the shared lanes only for this check. `Err` names
/// why it could not be proven; the caller builds afresh or refuses.
fn validate_submission_history_view(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    snapshot: &HistoryViewSnapshot,
) -> Result<(), &'static str> {
    let started = std::time::Instant::now();
    let unchanged = read_plain_history_view(
        main_root,
        repo,
        store,
        CONSUMER_VIEW_WAIT,
        |store, repository| {
            Ok(repository == snapshot.repository
                && !crate::operations::repository_wide_write_since(
                    store,
                    repository,
                    snapshot.generation,
                    &snapshot.pending,
                )?)
        },
    );
    crate::phase_telemetry::add(PLAN_REUSE_VALIDATE_HOLD, started.elapsed());
    match unchanged {
        HistoryViewRead::Read(true) => Ok(()),
        HistoryViewRead::Read(false) => Err(VIEW_WIDE_WRITE_RAN),
        HistoryViewRead::NotApplicable(cause) | HistoryViewRead::Unavailable(cause) => Err(cause),
    }
}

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

/// Run `read` with the shared lanes held, if the history view is the plain one
/// and no repository-wide write is running or unresolved. A busy lane or an
/// unresolved writer is retried, polling, for up to `wait`.
///
/// Why no lane is held across planning and replay: narrow writers -- other
/// sessions' pushes, commits and fetches -- hold these lanes shared and never
/// change the history view, so submit need not exclude them. A
/// repository-wide writer, the only kind that can, needs the lanes
/// exclusively; it cannot hold them while this shared hold lasts, and the
/// operation journal read under it (`HistoryViewSnapshot`) tells a later
/// reading whether one ran in between. Pinned object IDs alone do NOT make a
/// plan or replay immune: their Git calls honour replace refs and grafts, so
/// the same IDs can yield another graph and another tree. That is why the
/// view is read before planning and proven unchanged both before the plan is
/// reused and after the replay and base-tree capture, and why a replay that
/// cannot be proven is rebuilt once or refused, never verified. Replays write
/// only objects (`merge-tree --write-tree`, `commit-tree`), never a ref.
fn read_plain_history_view<T>(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    wait: std::time::Duration,
    mut read: impl FnMut(&crate::BrokerStore, &str) -> Result<T, crate::BrokerError>,
) -> HistoryViewRead<T> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        let unavailable =
            match crate::operations::try_acquire_local_repository_read_lanes(main_root, repo) {
                Ok(Some((repository, lanes))) => {
                    // Do not plan under a history view the lanes do not make
                    // complete: a shallow boundary, replace ref, or graft keeps the
                    // fresh-plan behavior.
                    if !repo.has_complete_unmodified_history().unwrap_or(false) {
                        return HistoryViewRead::NotApplicable(VIEW_OVERRIDDEN);
                    }
                    match crate::operations::has_unresolved_repository_wide_mutation(
                        store,
                        &repository,
                    ) {
                        Ok(false) => {
                            let result = match read(store, &repository) {
                                Ok(value) => HistoryViewRead::Read(value),
                                Err(error) => {
                                    crate::warn_unrecorded(
                                        "read coordinated operations for submission-plan reuse",
                                        Err::<(), _>(error),
                                    );
                                    HistoryViewRead::Unavailable(VIEW_UNREADABLE)
                                }
                            };
                            drop(lanes);
                            return result;
                        }
                        Ok(true) => VIEW_WIDE_WRITE_UNRESOLVED,
                        Err(error) => {
                            crate::warn_unrecorded(
                                "inspect coordinated operations for submission-plan reuse",
                                Err::<(), _>(error),
                            );
                            return HistoryViewRead::Unavailable(VIEW_UNREADABLE);
                        }
                    }
                }
                Ok(None) => match crate::operations::local_repository_has_coordination_key(repo) {
                    Ok(false) => return HistoryViewRead::NotApplicable(VIEW_NO_COORDINATION_KEY),
                    Ok(true) => VIEW_LANES_BUSY,
                    Err(error) => {
                        crate::warn_unrecorded(
                            "resolve the coordination key for submission-plan reuse",
                            Err::<(), _>(error),
                        );
                        return HistoryViewRead::Unavailable(VIEW_UNREADABLE);
                    }
                },
                // Lock files that cannot be opened cannot be held by a
                // coordinated repository-wide writer either: it refuses on the
                // same error. Nothing to coordinate against, as before.
                Err(error) => {
                    crate::warn_unrecorded(
                        "acquire the shared Git lanes for submission-plan reuse",
                        Err::<(), _>(error),
                    );
                    return HistoryViewRead::NotApplicable(VIEW_LANES_UNOPENABLE);
                }
            };
        if std::time::Instant::now() >= deadline {
            return HistoryViewRead::Unavailable(unavailable);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

impl SubmissionPlan {
    pub(crate) fn pending_owned_commit_ids(&self) -> Vec<String> {
        self.commits
            .iter()
            .filter(|commit| {
                commit.ownership == SubmissionCommitOwnership::SessionOwned
                    && commit.integration_state == SubmissionIntegrationState::Pending
            })
            .map(|commit| commit.commit.clone())
            .collect()
    }

    pub(crate) fn preservation_commit_ids(&self) -> Vec<String> {
        let pending = self.pending_owned_commit_ids();
        if !pending.is_empty() {
            return pending;
        }
        self.commits
            .iter()
            .filter(|commit| {
                commit.ownership == SubmissionCommitOwnership::Ambiguous
                    || commit.integration_state == SubmissionIntegrationState::Ambiguous
            })
            .map(|commit| commit.commit.clone())
            .collect()
    }

    pub(crate) fn automatic_repair_upstream(&self) -> Result<Option<String>, String> {
        if !self.safe {
            return Err(if self.warnings.is_empty() {
                "submission provenance is ambiguous".into()
            } else {
                self.warnings.join("; ")
            });
        }

        let Some(first_pending) = self.commits.iter().position(|commit| {
            commit.ownership == SubmissionCommitOwnership::SessionOwned
                && commit.integration_state == SubmissionIntegrationState::Pending
        }) else {
            return Ok(None);
        };
        let pending = &self.commits[first_pending..];
        if pending.iter().any(|commit| {
            commit.ownership != SubmissionCommitOwnership::SessionOwned
                || commit.integration_state != SubmissionIntegrationState::Pending
        }) {
            return Err(
                "pending session commits are interleaved with already integrated or inherited commits"
                    .into(),
            );
        }

        let first = &pending[0];
        if first.parents.len() != 1 {
            return Err(format!(
                "pending commit {} has {} parents; automatic repair supports only a linear pending suffix",
                first.commit,
                first.parents.len()
            ));
        }
        for commits in pending.windows(2) {
            if commits[1].parents.len() != 1 || commits[1].parents[0] != commits[0].commit {
                return Err(format!(
                    "pending commit {} does not directly follow {}; automatic repair supports only a linear pending suffix",
                    commits[1].commit, commits[0].commit
                ));
            }
        }
        Ok(first.parents.first().cloned())
    }
}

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

impl SubmissionReplay {
    pub(crate) fn retains_source_history(&self) -> bool {
        self.history_parent.is_some()
    }
}

#[derive(serde::Serialize)]
pub(crate) struct EarlyVerification {
    state: &'static str,
    gates: Vec<GateRunOutcome>,
}

impl EarlyVerification {
    pub(crate) fn state(&self) -> &'static str {
        self.state
    }

    pub(crate) fn metric_details(&self) -> serde_json::Value {
        serde_json::json!({
            "state": self.state,
            "executed_gates": self.gates.iter().filter(|gate| !gate.cached && gate.duration_ms.is_some_and(|ms| ms > 0)).count(),
            "cached_gates": self.gates.iter().filter(|gate| gate.cached).count(),
            "cancelled_gates": self.gates.iter().filter(|gate| gate.status == crate::GateStatus::Cancelled).count(),
            "executed_gate_ms": self.gates.iter().filter(|gate| !gate.cached).filter_map(|gate| gate.duration_ms).sum::<i64>(),
        })
    }

    fn skipped(state: &'static str) -> Self {
        Self {
            state,
            gates: Vec::new(),
        }
    }
}

struct EarlyGateProgress(std::sync::atomic::AtomicBool);

impl crate::gates::GateProgressSink for EarlyGateProgress {
    fn report(&self, line: &str) {
        eprintln!("{line}");
    }

    fn early_verification_cancelled(&self) -> Option<bool> {
        Some(self.0.load(std::sync::atomic::Ordering::Acquire))
    }
}

impl Broker {
    #[cfg(test)]
    fn observe_submission_plan_test_phase(&self, phase: crate::broker::SubmissionPlanTestPhase) {
        if let Some(observer) = &self.submission_plan_test_observer {
            observer(phase);
        }
    }

    /// Build the exact plan used by submission before creating a queue entry
    /// or running gates. Verify-only repositories use the same fetched-default
    /// base as submit, while the plan remains read-only when falling back to
    /// the integration branch. Replaying patches can create unreachable Git
    /// objects, but this operation changes neither refs nor worktrees.
    pub fn submission_plan(&mut self, session_id: i64) -> Result<SubmissionPlan, BrokerOpError> {
        let session = self.store().session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let session_head = checkout.head_commit()?;
        let base = match (
            self.upstream_verification_base(),
            self.integration_ahead_of_local_default(),
        ) {
            (Some(base), _) => base,
            (None, Some(ahead)) => ahead.verification_base(),
            (None, None) => {
                let (reference, commit) = self.integration_head_snapshot()?;
                VerificationBase {
                    source: VERIFIED_AGAINST_INTEGRATION,
                    reference,
                    commit,
                    fallback_reason: Some(VERIFY_ONLY_FALLBACK_REASON.to_string()),
                }
            }
        };
        let mut plan = self.build_submission_plan(&session, &session_head, &base.commit)?;
        let replay = self.replay_submission_plan(&plan)?;
        if replay.conflicts.is_empty() {
            plan.merged_tree_paths = self
                .repo_handle()
                .changed_between(&base.commit, &replay.tree)?;
        }
        Ok(plan)
    }

    /// Ensure the integration branch exists (created from the main
    /// checkout's HEAD with an explanatory event — issue #20) and return
    /// its current commit.
    ///
    /// A repository with a fetched default branch does not maintain
    /// integration: nothing lands through it, so the ref is neither created
    /// nor moved, and an existing one is reported where it is. Without a
    /// fetched default branch, integration follows the main checkout's HEAD
    /// (sessions themselves are cut from the local default branch). A ref that
    /// holds commits HEAD lacks, left by local promotion before it was
    /// removed, is never moved.
    pub fn integration_head(&mut self) -> Result<(String, String), BrokerOpError> {
        if self.upstream_verification_head().is_some() {
            return self.integration_head_snapshot();
        }
        let config = PromoteConfig::load(&self.main_root_path());
        let repo = self.repo_handle();
        if let Some(commit) = repo.resolve_ref(&config.branch) {
            // Issue #40: the integration branch follows main. Fast-forward
            // it when it is an ancestor of the main checkout's HEAD — i.e.
            // everything it holds is already in main, so nothing promoted
            // can be lost. When it holds unmerged promotions (not
            // reachable from HEAD), it is left strictly alone.
            let head = repo.head_commit()?;
            if commit != head && repo.is_ancestor(&commit, &head) {
                repo.update_branch_ref(&config.branch, &head)?;
                let payload =
                    crate::events::integration_refreshed_payload(&config.branch, &commit, &head);
                self.store().append_event(
                    crate::events::MERGE_INTEGRATION_REFRESHED,
                    None,
                    Some(&payload),
                )?;
                return Ok((config.branch, head));
            }
            return Ok((config.branch, commit));
        }
        let head = repo.head_commit()?;
        repo.update_branch_ref(&config.branch, &head)?;
        self.store().append_event(
            crate::events::MERGE_INTEGRATION_BRANCH_CREATED,
            None,
            Some(&crate::events::integration_branch_created_payload(
                &config.branch,
                &head,
            )),
        )?;
        Ok((config.branch, head))
    }

    /// The base a submission is simulated and gated against.
    ///
    /// The fetched default branch, never the integration branch: nothing is
    /// promoted there, and a pull request merged on the provider leaves
    /// integration behind, so it would verify the change against an old copy
    /// of the default branch. Without a fetched default branch submission falls
    /// back to integration, and the outcome says why. Never fetches.
    ///
    /// The one exception: with no fetched default branch, an integration
    /// branch that holds commits the local default branch lacks (left by
    /// local promotion before it was removed) is not what sessions are cut
    /// from, so gates and conflicts judged against it would weigh work the
    /// session does not hold. Submission verifies against the local default
    /// branch instead, and the outcome says so.
    pub(crate) fn submission_base(&mut self) -> Result<VerificationBase, BrokerOpError> {
        if let Some(base) = self.upstream_verification_base() {
            return Ok(base);
        }
        if let Some(ahead) = self.integration_ahead_of_local_default() {
            return Ok(ahead.verification_base());
        }
        let (reference, commit) = self.integration_head()?;
        Ok(VerificationBase {
            source: VERIFIED_AGAINST_INTEGRATION,
            reference,
            commit,
            fallback_reason: Some(VERIFY_ONLY_FALLBACK_REASON.to_string()),
        })
    }

    /// [`IntegrationAheadOfLocalDefault`] when this repository has no fetched
    /// default branch and its integration branch holds commits the local
    /// default branch (the one sessions are cut from) lacks. `None` with a
    /// fetched default branch, without an integration ref, when no local
    /// default branch can be chosen, or when integration holds nothing the
    /// local default branch lacks. Reads refs only.
    pub(crate) fn integration_ahead_of_local_default(
        &self,
    ) -> Option<IntegrationAheadOfLocalDefault> {
        if self.upstream_verification_head().is_some() {
            return None;
        }
        let config = PromoteConfig::load(&self.main_root_path());
        let repo = self.repo_handle();
        let integration = repo.resolve_ref(&format!("refs/heads/{}", config.branch))?;
        let start = self
            .select_session_start_base_with_promote(None, &config)
            .ok()?;
        if integration == start.commit || repo.is_ancestor(&integration, &start.commit) {
            return None;
        }
        let ahead = repo
            .commit_count_between(&start.commit, &integration)
            .ok()
            .filter(|ahead| *ahead > 0)?;
        let default_branch = start
            .ref_name
            .strip_prefix("refs/heads/")
            .unwrap_or(&start.ref_name)
            .to_string();
        Some(IntegrationAheadOfLocalDefault {
            branch: config.branch,
            integration,
            default_branch,
            default_commit: start.commit,
            ahead,
        })
    }

    /// The fetched default branch: the base sessions are compared against in
    /// place of integration, which nothing moves. `None` when no default
    /// branch is fetched. Never fetches.
    pub(crate) fn upstream_verification_head(&self) -> Option<(String, String)> {
        self.repo_handle().upstream_default()
    }

    /// The base a status or drift report compares against:
    /// [`Self::upstream_verification_head`] when there is one, otherwise
    /// [`Self::integration_head`].
    pub(crate) fn verification_head(&mut self) -> Result<(String, String), BrokerOpError> {
        match self.upstream_verification_head() {
            Some(head) => Ok(head),
            None => self.integration_head(),
        }
    }

    /// [`Self::verification_head`] without creating or moving any ref.
    pub(crate) fn verification_head_snapshot(&self) -> Result<(String, String), BrokerOpError> {
        match self.upstream_verification_head() {
            Some(head) => Ok(head),
            None => self.integration_head_snapshot(),
        }
    }

    fn upstream_verification_base(&self) -> Option<VerificationBase> {
        let (reference, commit) = self.repo_handle().upstream_default()?;
        Some(VerificationBase {
            source: VERIFIED_AGAINST_UPSTREAM,
            reference,
            commit,
            fallback_reason: None,
        })
    }

    /// Run only reusable gates on the exact replay of a pinned published
    /// head. A later submit still performs its usual ownership, base, tree,
    /// policy and cache identity checks. This warms the existing verdict
    /// store and does not create or update a submission queue entry.
    pub(crate) fn preverify_published_head(
        &mut self,
        session_id: i64,
        head: &str,
        base: &str,
    ) -> Result<EarlyVerification, BrokerOpError> {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let deadline = Instant::now() + Duration::from_secs(45);
        let _git_deadline = crate::git::limit_git_until(deadline);
        let admission = crate::phase_telemetry::span("gate_preverify_admission");
        if crate::git::graph_verification_environment_refusal().is_some() {
            return Ok(EarlyVerification::skipped("git_routing_unknown"));
        }
        self.check_submission_root_before_planning()?;
        let main_root = self.main_root_path();
        let repo = GitRepo::discover(&main_root)?;
        let session = self.store().session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        if checkout.root() == main_root || checkout.main_root()? != main_root {
            return Ok(EarlyVerification::skipped("not_an_isolated_session"));
        }
        let current = || {
            require_session_checkout_identity(&session, &checkout, Some(head)).is_ok()
                && repo
                    .upstream_default_checked()
                    .ok()
                    .flatten()
                    .is_some_and(|(_, commit)| commit == base)
        };
        if !current() {
            return Ok(EarlyVerification::skipped("superseded"));
        }
        let pushed = self.session_push_state(session_id)?;
        if pushed.remote_oid.as_deref() != Some(head) {
            return Ok(EarlyVerification::skipped("head_unpublished"));
        }
        let root_plan = self.worktree_root_plan()?;
        let Some(mut slot) =
            crate::verification::ExactTreeVerificationSlot::try_acquire_with_worktree_root_plan(
                &main_root,
                "merge-preverify",
                &root_plan,
            )?
        else {
            return Ok(EarlyVerification::skipped("busy"));
        };
        drop(admission);

        let replay = crate::phase_telemetry::span("gate_preverify_replay");
        let ownership = self.audit_submit_ownership(session_id)?;
        if !ownership.ok {
            return Ok(EarlyVerification::skipped("ownership_refused"));
        }
        self.require_trusted_policy_at_commit(base, Some(session_id))?;
        let gates = self
            .load_and_sync_gates_at_commit(base)?
            .unwrap_or_default();
        let gates: Vec<_> = gates
            .into_iter()
            .filter(|gate| gate.cache && !gate.content_gate_v1)
            .collect();
        if gates.is_empty() {
            return Ok(EarlyVerification::skipped("no_reusable_gates"));
        }
        let Some(history_view) =
            capture_submission_plan_history_view(&main_root, self.repo_handle(), self.store_ref())
        else {
            return Ok(EarlyVerification::skipped("history_unknown"));
        };
        let plan = self.build_submission_plan(&session, head, base)?;
        let simulation = self.replay_submission_plan(&plan)?;
        if !simulation.conflicts.is_empty() {
            return Ok(EarlyVerification::skipped("candidate_conflict"));
        }
        if simulation.tree == repo.commit_tree_id(base)? {
            return Ok(EarlyVerification::skipped("no_candidate_changes"));
        }
        if validate_submission_history_view(
            &main_root,
            self.repo_handle(),
            self.store_ref(),
            &history_view,
        )
        .is_err()
            || !current()
        {
            return Ok(EarlyVerification::skipped("superseded"));
        }
        if Instant::now() >= deadline {
            return Ok(EarlyVerification::skipped("budget_exhausted"));
        }
        let candidate = mint_verification_candidate(
            &repo,
            base,
            plan.pending_owned_commit_ids(),
            &simulation.tree,
            "chore(broker): prepare exact early verification candidate",
            &crate::attribution::Attribution::broker_only(),
            simulation.history_parent.as_deref(),
        )?;
        let changed = repo.gate_scope_changed_between(base, &candidate.commit)?;
        let selections = crate::gates::select_gates(&gates, &changed);
        let selected = selections.len();
        if selected == 0 {
            return Ok(EarlyVerification::skipped("no_gates_triggered"));
        }
        drop(replay);
        let slot_checkout = {
            let _span = crate::phase_telemetry::span("gate_preverify_checkout");
            slot.materialize(&repo, &candidate.commit)?
        };
        if !current() {
            return Ok(EarlyVerification::skipped("superseded"));
        }
        let storage = self.storage_context().gate_storage_locations();
        if let Some(path) = self.session_scratch_dir(session_id) {
            crate::session_scratch::remember_for_commands(session_id, &path);
        }
        let progress = EarlyGateProgress(std::sync::atomic::AtomicBool::new(false));
        let gate_results = {
            let _span = crate::phase_telemetry::span("gate_preverify_execution");
            std::thread::scope(|scope| {
                let (finished, completion) = std::sync::mpsc::channel::<()>();
                let progress = &progress;
                scope.spawn(move || {
                    while matches!(
                        completion.recv_timeout(Duration::from_millis(500)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        if !crate::git::with_git_deadline(Duration::from_secs(2), current) {
                            progress.0.store(true, Ordering::Release);
                            break;
                        }
                    }
                });
                let gates = crate::gates::run_early_verification(
                    self.store(),
                    &main_root,
                    &slot_checkout,
                    selections,
                    session_id,
                    base,
                    deadline,
                    progress,
                    storage,
                );
                drop(finished);
                gates
            })?
        };
        slot.cleanup();
        let state = if progress.0.load(Ordering::Acquire) {
            "superseded"
        } else if gate_results.is_empty() {
            "no_verdict"
        } else if gate_results.len() != selected
            || gate_results
                .iter()
                .any(|gate| gate.status != crate::GateStatus::Pass)
        {
            "incomplete"
        } else {
            "ready"
        };
        Ok(EarlyVerification {
            state,
            gates: gate_results,
        })
    }

    /// Submit a session's committed head for verification: queue (idempotent
    /// per head), simulate, and gate on the merged tree. Nothing is promoted;
    /// the work lands through the session's pull request. Uncommitted changes
    /// are NOT included — the head commit is the unit of verification.
    pub fn submit(&mut self, session_id: i64) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_with_policy(session_id, crate::gates::CachePolicy::Use)
    }

    /// Submit only if the session head is still `expected_head` at the point
    /// submit pins it; otherwise refuse with
    /// [`BrokerOpError::CapturedHeadMoved`] before any queue entry exists.
    /// Everything after that point (simulation, gates) works from
    /// the pinned queue entry, so the submitted commit is exactly the one the
    /// caller vouched for (#660).
    pub fn submit_expecting_head(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: &str,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, Some(expected_head), None)
    }

    /// Submit with an explicit policy for merged-tree gate cache lookup.
    pub fn submit_with_policy(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, None, None)
    }

    pub(crate) fn submit_for_queue(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: Option<&str>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, expected_head, coordinator)
    }

    fn submit_inner(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: Option<&str>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        // Refuse legacy and incomplete bindings before submission planning.
        // A fresh database may proceed, but its root is not created until the
        // non-root preflight has passed below.
        self.check_submission_root_before_planning()?;

        // Recorded from the first step: lease auditing and planning can take
        // minutes on a busy repository, and a silent submit looks hung.
        let progress = crate::submit_progress::SubmitProgress::start(
            &self.main_root_path(),
            session_id,
            crate::gates::heartbeat_interval(),
        );
        let session = self.store().session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let head = require_session_checkout_identity(&session, &checkout, None)?;
        // Compare-and-swap against the caller's commit at the point the head
        // is pinned; the identity re-check below keeps it pinned until the
        // queue entry records it.
        if let Some(expected) = expected_head
            && expected != head
        {
            return Err(BrokerOpError::CapturedHeadMoved {
                session_id,
                captured: expected.into(),
                actual: head.into_boxed_str(),
            });
        }
        // Most submissions on a repository that lands work through pull
        // requests arrive after the work has merged, and have nothing left to
        // verify. Learn that before the lease audit, which scans every live
        // session and is by far the largest fixed cost of a submit.
        progress.phase(crate::submit_progress::PHASE_CONTENT_CHECK);
        if let Some(empty) = self.content_empty_submission(&session, &head) {
            return self.submit_content_empty(&session, &checkout, &head, empty);
        }
        progress.phase("auditing lease ownership");
        let ownership = self.audit_submit_ownership(session_id)?;
        if !ownership.ok {
            return Err(BrokerOpError::OwnershipViolation {
                summary: ownership.failure_summary(),
                report: Box::new(ownership),
            });
        }
        // #42: where integration stood before the follows-main refresh below,
        // which a main-checkout session's gate selection must diff against.
        let pre_refresh = self.integration_tip();
        let base = self.submission_base()?.commit;
        // The base's gates judge this submission. Refuse an untrusted policy
        // before any queue row exists, so the refusal leaves no residue.
        self.require_trusted_policy_at_commit(&base, Some(session_id))?;

        // Provenance and replay planning are deterministic and ref-free. Run
        // them before creating a live queue row so a fail-closed ownership
        // decision cannot leave behind misleading `submitted` residue.
        // Keep the plan only as submit-invocation state: simulation rereads
        // the current session, base, and history inputs, reusing this plan only
        // when they still match and rebuilding it otherwise.
        // A coordinated `git replace` write can change provenance without
        // changing captured commit IDs. Submit holds no Git lane while it
        // plans and replays (other sessions' pushes, commits and fetches
        // must not queue behind minutes of planning): it reads the history
        // view here under a short shared hold, and the consumer proves it
        // unchanged under another before reusing the plan. Reuse is
        // optional: when the view cannot be read or proven, the consumer
        // builds the plan afresh.
        progress.phase("planning the submission");
        let history_view = capture_submission_plan_history_view(
            &self.main_root_path(),
            self.repo_handle(),
            self.store_ref(),
        );
        let plan = self
            .build_submission_plan(&session, &head, &base)
            .and_then(|plan| self.replay_submission_plan(&plan).map(|_| plan));
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.store().append_event(
                    crate::events::MERGE_SUBMISSION_PLANNING_FAILED,
                    Some(session_id),
                    Some(&crate::events::merge_submission_planning_failed_payload(
                        &head,
                        submission_planning_failure_class(&error),
                    )),
                )?;
                return Err(error);
            }
        };
        let prepared_plan = history_view.map(|history_view| PreparedSubmissionReuse {
            prepared: PreparedSubmissionPlan::new(&session, &head, &base, plan),
            history_view,
        });
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::PreflightPlanReady,
        );

        // Planning can be expensive. Refuse if the checkout changed identity
        // while it ran so a branch switch or new head cannot redirect the
        // queued submission away from the session snapshot.
        require_session_checkout_identity(&session, &checkout, Some(&head))?;

        // Root creation is an explicit submit side effect. Keep it after the
        // ownership, policy, provenance, replay, and checkout checks, and
        // before the queue row records this submission. No Git lane is held
        // here, so waiting for another checkout's lifecycle claim delays no
        // other session's Git write.
        let lifecycle_claim = self.claim_worktree_lifecycle()?;
        self.prepare_worktree_root_for_submission()?;
        let entry = self.store().submit(session_id, &head, &base)?;
        drop(lifecycle_claim);
        self.supersede_older_entries(session_id, entry.id)?;
        let mut outcome = self.simulate_and_gate_with_policy(
            entry.id,
            cache_policy,
            pre_refresh,
            Some(&progress),
            prepared_plan,
            coordinator,
        )?;
        outcome.lease_warnings = ownership.warned_leases;
        self.attach_overlap_changes(
            session_id,
            &ownership.changed_paths,
            &mut outcome.lease_warnings,
        );
        Ok(outcome)
    }

    /// A new head supersedes this session's older in-flight entries: without
    /// this, a stale conflicted entry would be re-simulated (and re-announced)
    /// on every future promotion.
    fn supersede_older_entries(
        &mut self,
        session_id: i64,
        current_entry_id: i64,
    ) -> Result<(), BrokerOpError> {
        let stale: Vec<i64> = self
            .store()
            .merge_queue()?
            .into_iter()
            .filter(|e| {
                e.session_id == session_id
                    && e.id != current_entry_id
                    && matches!(
                        e.status,
                        MergeStatus::Submitted
                            | MergeStatus::Simulating
                            | MergeStatus::Verified
                            | MergeStatus::Conflict
                            | MergeStatus::Rejected
                    )
            })
            .map(|e| e.id)
            .collect();
        for stale_id in stale {
            self.store()
                .set_merge_status(stale_id, MergeStatus::Superseded, None, None)?;
        }
        Ok(())
    }

    /// Whether replaying this submission onto its verification base leaves the
    /// base's tree unchanged, with what was computed to learn it.
    ///
    /// A probe, never a verdict on anything else: every failure, conflict or
    /// doubt answers `None` and the ordinary path decides, reporting its own
    /// errors in its own order. Primary-checkout sessions are excluded because
    /// their submit must still gate and record main's movement.
    fn content_empty_submission(
        &mut self,
        session: &crate::types::Session,
        head: &str,
    ) -> Option<ContentEmptySubmission> {
        let _span = crate::phase_telemetry::span("content_empty_probe");
        if Path::new(&session.worktree_path) == self.main_root_path() {
            return None;
        }
        let verification = self.submission_base().ok()?;
        let base_tree = self
            .repo_handle()
            .commit_tree_id(&verification.commit)
            .ok()?;
        // One plain merge simulation screens out every submission that still
        // carries content, so those pay nothing more here: planning reads the
        // patch history of both sides and must run only once for them.
        let screen = self
            .repo_handle()
            .merge_tree_simulate(&verification.commit, head)
            .ok()?;
        if !screen.conflicts.is_empty() || screen.tree != base_tree {
            return None;
        }
        // The screen merges everything since the merge base; the verdict that
        // is recorded comes from the same plan and replay submit always uses.
        let plan = self
            .build_submission_plan(session, head, &verification.commit)
            .ok()?;
        let replay = self.replay_submission_plan(&plan).ok()?;
        if !replay.conflicts.is_empty() {
            return None;
        }
        (replay.tree == base_tree).then_some(ContentEmptySubmission {
            verification,
            plan,
            tree: replay.tree,
        })
    }

    /// Record a submission the probe found content-empty, without the lease
    /// audit or a second plan.
    ///
    /// The outcome is recorded against exactly the base and tree the probe
    /// compared, so it stays true even if the base moves meanwhile. The lease
    /// audit is skipped because it guards paths a submission would change, and
    /// this one changes none. Trust, checkout identity, the lifecycle claim and
    /// the queue row are kept as on the ordinary path.
    fn submit_content_empty(
        &mut self,
        session: &crate::types::Session,
        checkout: &GitRepo,
        head: &str,
        empty: ContentEmptySubmission,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let _span = crate::phase_telemetry::span("content_empty_fast_path");
        let ContentEmptySubmission {
            verification,
            plan,
            tree,
        } = empty;
        let base = verification.commit.clone();
        self.require_trusted_policy_at_commit(&base, Some(session.id))?;
        require_session_checkout_identity(session, checkout, Some(head))?;
        let lifecycle_claim = self.claim_worktree_lifecycle()?;
        self.prepare_worktree_root_for_submission()?;
        let entry = self.store().submit(session.id, head, &base)?;
        drop(lifecycle_claim);
        self.supersede_older_entries(session.id, entry.id)?;
        self.store()
            .set_merge_status(entry.id, MergeStatus::Simulating, None, None)?;
        let mut outcome = self.record_content_empty(&entry, session, &base, &tree, plan)?;
        outcome.verified_against = Some(verification);
        Ok(outcome)
    }

    /// Record that a clean replay left the base's tree unchanged: supersede the
    /// entry as content-empty.
    fn record_content_empty(
        &mut self,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
        tree: &str,
        submission_plan: SubmissionPlan,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let details = serde_json::json!({
            "base": base,
            "reason": "submission produces no content change",
            "pending_session_owned_commits": submission_plan.pending_owned_commit_ids(),
        });
        self.store().record_content_empty_supersession(
            entry.id,
            base,
            tree,
            &details.to_string(),
        )?;
        clear_action_required(Path::new(&session.worktree_path));
        Ok(SubmitOutcome {
            entry: self.queue_entry(entry.id)?,
            submission_plan,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
            gate_outcomes: Vec::new(),
            graph_integrity: None,
            gate_verification: SubmissionGateVerification::not_run(),
            no_changes: true,
            lease_warnings: Vec::new(),
            verified_against: None,
            queued_batch: None,
            promoted: false,
            promotion_suppressed: None,
        })
    }

    /// Simulate (and, when clean, gate) one queue entry against the
    /// CURRENT integration head. Rebinds the entry's base if the branch
    /// moved since submission.
    pub fn simulate_and_gate(&mut self, entry_id: i64) -> Result<SubmitOutcome, BrokerOpError> {
        let pre_refresh = self.integration_tip();
        self.simulate_and_gate_with_policy(
            entry_id,
            crate::gates::CachePolicy::Use,
            pre_refresh,
            None,
            None,
            None,
        )
    }

    fn simulate_and_gate_with_policy(
        &mut self,
        entry_id: i64,
        cache_policy: crate::gates::CachePolicy,
        pre_refresh: Option<String>,
        progress: Option<&crate::submit_progress::SubmitProgress>,
        prepared_plan: Option<PreparedSubmissionReuse>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        // #42: `pre_refresh` is where the integration branch stood BEFORE the
        // follows-main refresh, read by the caller before its first refresh.
        // Gate selection must diff against this —
        // for a main-checkout session the refresh fast-forwards the base
        // onto the session's own commits, and diffing against the
        // refreshed base yields an empty set (the observed `gates:[]`
        // vacuous verify). Diffing against the pre-refresh head selects
        // gates for the work actually being accepted; for worktree
        // sessions the two are equal (or the pre-refresh diff is a safe
        // superset when integration lagged main).
        let verification = self.submission_base()?;
        // The follows-main refresh only concerns integration. Verified against
        // the default branch, the base is the base: nothing was refreshed.
        let pre_refresh =
            pre_refresh.filter(|_| verification.source == VERIFIED_AGAINST_INTEGRATION);
        let base = verification.commit.clone();
        let mut outcome = self.simulate_and_gate_against(
            entry_id,
            cache_policy,
            SimulationBase { base, pre_refresh },
            progress,
            prepared_plan,
            coordinator.filter(|_| verification.source == VERIFIED_AGAINST_UPSTREAM),
        )?;
        outcome.verified_against = Some(verification);
        Ok(outcome)
    }

    /// The consumer's own reading of the history view, waiting briefly for a
    /// repository-wide writer to release the lanes.
    fn read_consumer_history_view(&self, main_root: &Path) -> HistoryViewRead<HistoryViewSnapshot> {
        read_submission_history_view(
            main_root,
            self.repo_handle(),
            self.store_ref(),
            CONSUMER_VIEW_WAIT,
        )
    }

    /// Build or reuse the plan, replay it onto `base`, and capture the paths
    /// it changes and the base tree: everything the gates will judge.
    fn plan_and_replay(
        &self,
        prepared_plan: Option<PreparedSubmissionPlan>,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
    ) -> Result<(SubmissionPlan, SubmissionReplay, String), BrokerOpError> {
        let offered = prepared_plan.is_some();
        let rebuilt = std::cell::Cell::new(false);
        let mut submission_plan = build_or_reuse_submission_plan(
            self.repo_handle(),
            prepared_plan,
            entry,
            session,
            &entry.head_commit,
            base,
            || {
                rebuilt.set(true);
                self.build_submission_plan(session, &entry.head_commit, base)
            },
        )?;
        if offered {
            crate::phase_telemetry::add(
                if rebuilt.get() {
                    PLAN_REUSE_INPUTS_MOVED
                } else {
                    PLAN_REUSE_REUSED
                },
                std::time::Duration::ZERO,
            );
        }
        let simulation = self.replay_submission_plan(&submission_plan)?;
        if simulation.conflicts.is_empty() {
            submission_plan.merged_tree_paths =
                self.repo_handle().changed_between(base, &simulation.tree)?;
        }
        let base_tree = self.repo_handle().commit_tree_id(base)?;
        Ok((submission_plan, simulation, base_tree))
    }

    /// The one rebuild: read the view afresh, build and replay under it, and
    /// prove it unchanged afterwards. Anything short of that refuses, naming
    /// both causes; there is no further retry.
    fn replay_once_more(
        &self,
        main_root: &Path,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
        first_cause: &'static str,
    ) -> Result<(SubmissionPlan, SubmissionReplay, String), BrokerOpError> {
        let refuse = |cause: &'static str| {
            crate::phase_telemetry::add(REPLAY_VIEW_REFUSED, std::time::Duration::ZERO);
            BrokerOpError::SubmissionHistoryViewMoved {
                session_id: entry.session_id,
                first_cause,
                cause,
            }
        };
        let snapshot = match self.read_consumer_history_view(main_root) {
            HistoryViewRead::Read(snapshot) => snapshot,
            HistoryViewRead::NotApplicable(cause) | HistoryViewRead::Unavailable(cause) => {
                return Err(refuse(cause));
            }
        };
        let replayed = self.plan_and_replay(None, entry, session, base)?;
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::RebuildBaseTreeCaptured,
        );
        match validate_submission_history_view(
            main_root,
            self.repo_handle(),
            self.store_ref(),
            &snapshot,
        ) {
            Ok(()) => {
                crate::phase_telemetry::add(REPLAY_VIEW_REBUILT, std::time::Duration::ZERO);
                Ok(replayed)
            }
            Err(cause) => Err(refuse(cause)),
        }
    }

    fn simulate_and_gate_against(
        &mut self,
        entry_id: i64,
        cache_policy: crate::gates::CachePolicy,
        simulation_base: SimulationBase,
        progress: Option<&crate::submit_progress::SubmitProgress>,
        prepared_plan: Option<PreparedSubmissionReuse>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        let SimulationBase { base, pre_refresh } = simulation_base;
        let entry = self
            .store()
            .merge_queue()?
            .into_iter()
            .find(|e| e.id == entry_id)
            .ok_or(crate::BrokerError::SessionNotFound(entry_id))?;
        let session = self.store().session(entry.session_id)?;
        // Re-simulation reaches here without submit (queue drain after another
        // promotion), and the base may have moved onto a new policy. Checked
        // before the entry changes state, so a refusal leaves it as it was.
        self.require_trusted_policy_at_commit(&base, Some(entry.session_id))?;
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::ConsumerStarting,
        );
        // A plan whose history view cannot be proven unchanged since it was
        // built is built again, here, against the freshly read base; a moved
        // base or session input rebuilds it too (`PreparedSubmissionPlan::
        // matches`). Nothing stale is reused.
        let main_root = self.main_root_path();
        let (prepared_plan, view) = match prepared_plan {
            Some(reuse) => match validate_submission_history_view(
                &main_root,
                self.repo_handle(),
                self.store_ref(),
                &reuse.history_view,
            ) {
                Ok(()) => (
                    Some(reuse.prepared),
                    HistoryViewRead::Read(reuse.history_view),
                ),
                Err(_) => {
                    crate::phase_telemetry::add(PLAN_REUSE_INVALIDATED, std::time::Duration::ZERO);
                    (None, self.read_consumer_history_view(&main_root))
                }
            },
            None => (None, self.read_consumer_history_view(&main_root)),
        };
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::ConsumerViewChecked,
        );

        if let Some(progress) = progress {
            progress.phase("simulating the merge");
        }
        // The replay and base tree are what gates verify, and their Git calls
        // honour replace refs and grafts: prove they ran under the view read
        // before them, or build and replay once more under a fresh reading
        // and prove that, or refuse. Never verify an unproven replay.
        let (submission_plan, simulation, base_tree) = match view {
            HistoryViewRead::NotApplicable(_) => {
                let replayed = self.plan_and_replay(prepared_plan, &entry, &session, &base)?;
                #[cfg(test)]
                self.observe_submission_plan_test_phase(
                    crate::broker::SubmissionPlanTestPhase::BaseTreeCaptured,
                );
                crate::phase_telemetry::add(REPLAY_VIEW_UNCOORDINATED, std::time::Duration::ZERO);
                replayed
            }
            HistoryViewRead::Read(snapshot) => {
                let replayed = self.plan_and_replay(prepared_plan, &entry, &session, &base)?;
                #[cfg(test)]
                self.observe_submission_plan_test_phase(
                    crate::broker::SubmissionPlanTestPhase::BaseTreeCaptured,
                );
                match validate_submission_history_view(
                    &main_root,
                    self.repo_handle(),
                    self.store_ref(),
                    &snapshot,
                ) {
                    Ok(()) => {
                        crate::phase_telemetry::add(
                            REPLAY_VIEW_VALIDATED,
                            std::time::Duration::ZERO,
                        );
                        replayed
                    }
                    Err(cause) => {
                        self.replay_once_more(&main_root, &entry, &session, &base, cause)?
                    }
                }
            }
            HistoryViewRead::Unavailable(cause) => {
                self.replay_once_more(&main_root, &entry, &session, &base, cause)?
            }
        };
        let main_checkout_session = Path::new(&session.worktree_path) == self.main_root_path();
        self.store()
            .set_merge_status(entry.id, MergeStatus::Simulating, None, None)?;

        if !simulation.conflicts.is_empty() {
            // Conflict: reject before any gate runs, name the blocking
            // session when a lease matches, and message the agent via a
            // file drop in its worktree (#21).
            let blocking = self.blocking_sessions(entry.session_id, &simulation.conflicts)?;
            let details = serde_json::json!({
                "conflicts": simulation.conflicts,
                "conflict_details": simulation.conflict_details,
                "blocking_sessions": blocking,
                "base": base,
            });
            self.store().set_merge_status(
                entry.id,
                MergeStatus::Conflict,
                Some(&simulation.tree),
                Some(&details.to_string()),
            )?;
            write_action_required(
                Path::new(&session.worktree_path),
                &entry,
                &simulation.conflict_details,
                &blocking,
                &base,
            );
            let entry = self.queue_entry(entry.id)?;
            return Ok(SubmitOutcome {
                entry,
                submission_plan,
                conflicts: simulation.conflicts,
                conflict_details: simulation.conflict_details,
                gate_outcomes: Vec::new(),
                graph_integrity: None,
                gate_verification: SubmissionGateVerification::not_run(),
                no_changes: false,
                lease_warnings: Vec::new(),
                verified_against: None,
                queued_batch: None,
                promoted: false,
                promotion_suppressed: None,
            });
        }

        // A clean replay that leaves integration's tree unchanged has
        // nothing to verify or promote. This is a normal terminal outcome
        // when every owned patch already landed (or is content-empty), and
        // a vital safety signal when a corrupted ownership baseline hid real
        // work: never manufacture a successful parent-tree promotion.
        // Primary-checkout sessions are the deliberate exception: the
        // follows-main refresh has already advanced integration to their
        // HEAD, and submit still needs to gate and record that externally
        // visible main movement.
        if simulation.tree == base_tree && !main_checkout_session {
            return self.record_content_empty(
                &entry,
                &session,
                &base,
                &simulation.tree,
                submission_plan,
            );
        }

        // Clean merge: materialize as a commit and run affected gates in the
        // stable, locked verification slot. The checkout is still disposable,
        // but its source path remains constant so build tools can reuse safe
        // path-sensitive fingerprints across queue entries.
        // Credit everyone in the chain: the human authors, the broker commits,
        // and the agent that did the work is named in a trailer.
        //
        // The session row is the ONLY source here. Promotion can run from a
        // different process than the agent's (another session's submit, or a
        // queue drain), so AETHYME_AGENT in this process would credit whoever
        // happened to trigger the merge. `start`/`adopt` resolve the env
        // fallback once, while it is still the right agent's environment.
        let agent = session
            .agent_identity
            .as_deref()
            .and_then(crate::attribution::Identity::parse);
        let attribution = crate::attribution::for_promote(&self.main_root_path(), agent);
        // The subject is a conventional commit so that
        // `aethyme repo lint-commit-message` accepts a broker promotion.
        // `chore` is honest: the substantive change is the session's own
        // commits, which the merge carries, not this integration commit.
        let mut verification_message = format!(
            "{}{}",
            promotion_subject(session.id, session.task.as_deref()),
            attribution.trailer_block()
        );
        let inputs = submission_plan.pending_owned_commit_ids();
        let pending_messages = inputs
            .iter()
            .map(|commit| self.repo_handle().commit_message(commit))
            .collect::<Result<Vec<_>, _>>()?
            .join("\n");
        append_verification_contract(&mut verification_message, &pending_messages);
        let candidate = mint_verification_candidate(
            self.repo_handle(),
            &base,
            inputs,
            &simulation.tree,
            &verification_message,
            &attribution,
            simulation.history_parent.as_deref(),
        )?;
        // Governed submissions require the candidate's own fresh receipts.
        let governed = knowledge::governed(self.repo_handle(), &candidate)?;
        let coordinator = coordinator.filter(|_| !governed);
        let cache_policy = if governed {
            crate::gates::CachePolicy::Bypass
        } else {
            cache_policy
        };
        let merge_commit = candidate.commit.as_str();
        let verify_base = pre_refresh.as_deref().unwrap_or(&base);
        let changed = self
            .repo_handle()
            .gate_scope_changed_between(verify_base, merge_commit)?;
        // One of a small pool of stable slots, not one repository-wide slot:
        // two sessions verifying different merged trees have no reason to
        // exclude each other, and a single slot made verification serial no
        // matter how many sessions were submitting. Promotion stays safe
        // because `promote` advances the ref only from the base it verified.
        //
        // The two other slot users (`graph-integrity`, `gate-doctor-probe`)
        // keep the repository-scoped slot: each verifies a single tree it has
        // just chosen, and serialising them against each other is correct --
        // they are diagnostics, not throughput.
        if let Some(progress) = progress {
            progress.phase(crate::submit_progress::PHASE_WAITING_FOR_SLOT);
        }
        let main_root = self.main_root_path();
        let worktree_root_plan = self.worktree_root_plan()?;
        let coordinator = coordinator.filter(|_| {
            entry.status == MergeStatus::Submitted
                && entry.details_json.is_none()
                && entry.base_commit == base
                && !main_checkout_session
        });
        let verification_slot = match self.admit_queued_verification(
            &main_root,
            &worktree_root_plan,
            &entry,
            &base,
            &submission_plan.merged_tree_paths,
            coordinator,
            cache_policy,
            progress,
        )? {
            batch::QueuedAdmission::Single(slot) => slot,
            batch::QueuedAdmission::Verified(receipt) => {
                let details = serde_json::json!({
                    "reason": "a waiting group was verified as a whole",
                    "queued_batch_candidate": receipt.candidate,
                });
                self.store().record_queued_batch_supersession(
                    entry.id,
                    entry.session_id,
                    &details.to_string(),
                )?;
                return Ok(SubmitOutcome {
                    entry: self.queue_entry(entry.id)?,
                    submission_plan,
                    conflicts: Vec::new(),
                    conflict_details: Vec::new(),
                    gate_outcomes: Vec::new(),
                    graph_integrity: None,
                    gate_verification: SubmissionGateVerification::not_run(),
                    no_changes: false,
                    lease_warnings: Vec::new(),
                    verified_against: None,
                    queued_batch: Some(receipt),
                    promoted: false,
                    promotion_suppressed: None,
                });
            }
        };
        if let Some(progress) = progress {
            progress.phase(crate::submit_progress::PHASE_VERIFYING);
        }
        // Owned through an `Option` so the gates can give the slot back while
        // they wait for admission and take another one before executing.
        let mut verification_slot = Some(verification_slot);
        let sim_worktree = verification_slot
            .as_mut()
            .expect("the slot was just admitted")
            .materialize(self.repo_handle(), merge_commit)?;
        // Verification policy comes from the base the change lands on, never
        // from the merged tree: otherwise a session could weaken or delete the
        // gates and graph policy that judge it. A policy change a session makes
        // applies to the submissions after it lands.
        if let Some(progress) = progress {
            progress.subphase("checking graph and selecting gates");
        }
        let selection_policy = crate::phase_telemetry::span("submit_selection_policy_load");
        let graph_policy =
            crate::graph_integrity::load_graph_policy_at_commit(self.repo_handle(), &base)?;
        let graph_policy_changed =
            crate::graph_integrity::load_graph_policy_at_commit(self.repo_handle(), merge_commit)
                .map_or(true, |merged| merged != graph_policy);
        drop(selection_policy);
        // The slot was just materialized from `merge_commit`, whose tree is
        // the simulated tree, and nothing has written to it since.
        let graph_integrity = {
            let _span = crate::phase_telemetry::span("submit_graph_integrity");
            crate::graph_integrity::verify_disposable_checkout_of_tree(
                &sim_worktree,
                &graph_policy,
                &simulation.tree,
            )
        };
        if graph_integrity.enforced {
            self.store().append_event(
                crate::events::GRAPH_INTEGRITY_CHECKED,
                Some(entry.session_id),
                Some(&crate::events::graph_integrity_checked_payload(
                    &graph_integrity,
                )),
            )?;
        }
        // Conflict-only brokering is valid: a repo with no gates.toml gets
        // textual merge simulation and promotion on clean merges, with zero
        // verification — recorded explicitly so nobody mistakes it for a
        // passing check run. A *malformed* gates.toml at the base stays a
        // hard error (broken intent, not absent intent).
        let gate_load = crate::phase_telemetry::span("submit_gate_definitions_load");
        let (gates, gate_configuration_present) = match self.load_and_sync_gates_at_commit(&base)? {
            Some(gates) => (gates, true),
            None => (Vec::new(), false),
        };
        let gate_policy_changed = self.repo_handle().config_toml_at_commit(&base, "gates")?
            != self
                .repo_handle()
                .config_toml_at_commit(merge_commit, "gates")?;
        drop(gate_load);
        if gate_policy_changed || graph_policy_changed {
            self.store().append_event(
                crate::events::MERGE_POLICY_DEFERRED,
                Some(entry.session_id),
                Some(&crate::events::merge_policy_deferred_payload(
                    &base,
                    gate_policy_changed,
                    graph_policy_changed,
                )),
            )?;
        }
        let configured_gates = gates.len();
        // A stale or unverifiable graph is recorded above and reported with
        // the submission; it never stops the gates or the promotion (#280).
        let storage = self.storage_context().gate_storage_locations();
        // Gate commands for this session get its scratch directory
        // (`AETHYME_SESSION_SCRATCH_DIR`) when it has one; none is created here.
        if let Some(path) = self.session_scratch_dir(entry.session_id) {
            crate::session_scratch::remember_for_commands(entry.session_id, &path);
        }
        if let Some(progress) = progress {
            progress.subphase("executing gates");
        }
        // A slot the gates give back goes to the trash in one rename, as the
        // final one does below, so it frees at once.
        let trash = self.verification_slot_trasher(entry.session_id);
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut verification_slot,
            &main_root,
            MERGE_VERIFICATION_NAMESPACE,
            MERGE_VERIFICATION_SLOTS,
            &worktree_root_plan,
            merge_commit,
            progress,
        )
        .with_trash(&trash);
        let gate_run_id = format!("submit:{}:{}", entry.id, simulation.tree);
        let proof_start = governed
            .then(|| knowledge::begin(self.store_ref()))
            .transpose()?;
        let gates_started = std::time::Instant::now();
        let gate_outcomes = crate::gates::run_affected_for_submit_in(
            self.store(),
            &main_root,
            &sim_worktree,
            &gates,
            &changed,
            verify_base,
            Some(entry.session_id),
            cache_policy,
            progress,
            storage,
            Some(&handoff),
        );
        handoff.record_telemetry();
        // One rename into the trash instead of Git deleting the whole tree
        // inline (21 s a submit on the busiest repository); Git's removal
        // stays the fallback. After a handoff this is the slot held now; a
        // slot given back was trashed (or cleaned up) when it was released.
        if let Some(slot) = verification_slot.as_mut()
            && !self.trash_verification_slot(slot.path(), entry.session_id)
        {
            slot.cleanup();
        }
        // Promotion may re-simulate another in-flight entry, and a stale
        // verification may recursively re-simulate this entry. Both paths
        // acquire the same stable slot. Release the non-reentrant flock
        // before either path is reachable or one process deadlocks itself.
        drop(verification_slot);
        if let Some(progress) = progress {
            progress.phase("recording the verdict");
        }
        let gate_outcomes = match gate_outcomes {
            Ok(outcomes) => outcomes,
            Err(error) => {
                let mut event = crate::audit::NewBrokerEvent::new(
                    crate::audit::BrokerStage::GateRun,
                    crate::audit::BrokerOutcome::Error,
                    i64::try_from(gates_started.elapsed().as_millis()).unwrap_or(i64::MAX),
                );
                event.session_id = Some(entry.session_id);
                event.base_target_sha = Some(base.clone());
                event.head_commit_sha = Some(candidate.commit.clone());
                event.files_touched_count = i64::try_from(changed.len()).unwrap_or(i64::MAX);
                event.metadata = serde_json::json!({
                    "gate_run_id": gate_run_id,
                    "queue_entry_id": entry.id,
                    "status": "error",
                    "failure_class": "gate_execution_error",
                });
                crate::warn_unrecorded(
                    "record failed submit gate telemetry",
                    self.store().record_broker_event(&main_root, event),
                );
                return Err(error);
            }
        };
        for outcome in &gate_outcomes {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::GateRun,
                if outcome.status.as_str() == "pass" {
                    crate::audit::BrokerOutcome::Ok
                } else {
                    crate::audit::BrokerOutcome::GateFailed
                },
                outcome.duration_ms.unwrap_or_default(),
            );
            event.session_id = Some(entry.session_id);
            event.base_target_sha = Some(base.clone());
            event.head_commit_sha = Some(candidate.commit.clone());
            event.files_touched_count = i64::try_from(changed.len()).unwrap_or(i64::MAX);
            event.metadata = serde_json::json!({
                "gate_run_id": gate_run_id,
                "queue_entry_id": entry.id,
                "gate": outcome.gate,
                "status": outcome.status.as_str(),
                "cached": outcome.cached,
                "candidate_tree": simulation.tree,
            });
            crate::warn_unrecorded(
                "record submit gate telemetry",
                self.store().record_broker_event(&main_root, event),
            );
        }

        // A gate the host stopped from judging the change is not a verdict on
        // the change. Collapsing it into `Rejected` tells the agent its correct
        // work is broken, which is untrue and teaches agents to stop reading
        // rejections. Measured over 30 days: 34% of all gate failures on this
        // repository were host faults, and 40% of submits failed.
        //
        // The submission is deferred only when *every* gate that did not pass
        // is a host fault the broker observed itself (see
        // `GateRunOutcome::is_host_fault`). A genuine failure anywhere is still a
        // rejection, so a deferral can never hide one. The finding is still
        // printed and recorded in the entry's details -- `Deferred`, not
        // silent success.
        let knowledge_pass = match proof_start {
            Some(start) => knowledge::check(
                self,
                entry.session_id,
                &candidate,
                &gates,
                &gate_outcomes,
                start,
            )?,
            None => true,
        };
        let verdict = match gate_verdict(&gate_outcomes) {
            GateVerdict::Passed if !knowledge_pass => GateVerdict::Failed,
            result => result,
        };
        let deferred = verdict == GateVerdict::Deferred;
        let all_pass = verdict == GateVerdict::Passed;
        let gate_verification = SubmissionGateVerification {
            status: if !knowledge_pass && !deferred {
                SubmissionGateVerificationStatus::Failed
            } else if !gate_configuration_present {
                SubmissionGateVerificationStatus::NoConfiguration
            } else if gate_outcomes.is_empty() {
                SubmissionGateVerificationStatus::NoGatesTriggered
            } else if deferred {
                SubmissionGateVerificationStatus::Deferred
            } else if all_pass {
                SubmissionGateVerificationStatus::Passed
            } else {
                SubmissionGateVerificationStatus::Failed
            },
            configured_gates,
            selected_gates: gate_outcomes.len(),
            executed_gates: gate_outcomes
                .iter()
                .filter(|outcome| !outcome.cached)
                .count(),
            cached_gates: gate_outcomes
                .iter()
                .filter(|outcome| outcome.cached)
                .count(),
        };
        let mut details = serde_json::json!({
            "merge_commit": candidate.commit.as_str(),
            "base": candidate.base.as_str(),
            "gates": gate_outcomes.iter().map(|o| {
                let mut gate = serde_json::json!({
                    "gate": o.gate,
                    "tree_hash": o.tree_hash,
                    "status": o.status,
                    "failure_class": o.failure_class,
                    "cached": o.cached,
                });
                // Only when true, like `GateRunOutcome::host_fault`: these
                // details become the `merge.verified` payload, whose gate
                // fields are frozen (contract_v1), and a verified entry never
                // has a host fault.
                if o.is_host_fault() {
                    gate["host_fault"] = serde_json::Value::Bool(true);
                }
                gate
            }).collect::<Vec<_>>(),
        });
        if !knowledge_pass && !deferred {
            details["knowledge_blocked"] = serde_json::Value::Bool(true);
        }
        if deferred {
            // The explicit marker is what `status` and `finish` read to tell a
            // deferred entry from one still in flight; both are `Submitted`.
            details["deferred"] = serde_json::Value::Bool(true);
            // The host could not judge the change. Leave the entry submitted so
            // a later `submit` -- or the re-simulation that follows another
            // entry's promotion -- runs it again, and say exactly which gate
            // could not run: the next action is to free the resource, not to
            // edit code that has not been shown to be wrong.
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Submitted,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
        } else if all_pass {
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Verified,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
            clear_action_required(Path::new(&session.worktree_path));
            let verified_entry = self.queue_entry(entry.id)?;
            self.record_review_submission(&verified_entry)?;
            self.stage_distillation(
                &verified_entry,
                &candidate.base,
                &candidate.commit,
                std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() == Ok("1")
                    && !gate_outcomes.is_empty()
                    && gate_outcomes
                        .iter()
                        .all(|run| !run.cached && run.status == crate::GateStatus::Pass),
            )?;
        } else {
            self.store().set_merge_status_with_candidate(
                entry.id,
                MergeStatus::Rejected,
                Some(candidate.tree.as_str()),
                Some(&details.to_string()),
                &candidate,
            )?;
        }

        // Nothing is promoted: the work lands through the session's pull
        // request. Say so on a verified entry, so a verified-but-unmoved result
        // never reads as a silent failure.
        let promotion_config_warning = PromoteConfig::load_with_warning(&self.main_root_path()).1;
        let promotion_suppressed = all_pass.then(|| {
            let reason = "verified; the work lands through the session's pull request, so \
                          nothing was moved locally";
            match promotion_config_warning.as_deref() {
                Some(warning) => format!("{reason}; {warning}"),
                None => reason.to_string(),
            }
        });
        let entry = self.queue_entry(entry.id)?;
        Ok(SubmitOutcome {
            entry,
            submission_plan,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
            gate_outcomes,
            graph_integrity: Some(graph_integrity),
            gate_verification,
            no_changes: false,
            lease_warnings: Vec::new(),
            verified_against: None,
            queued_batch: None,
            promoted: false,
            promotion_suppressed,
        })
    }

    pub(crate) fn replay_submission_plan(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<SubmissionReplay, BrokerOpError> {
        if !plan.safe {
            let mut reason = if plan.warnings.is_empty() {
                "commit provenance is ambiguous".into()
            } else {
                plan.warnings.join("; ")
            };
            if plan
                .warnings
                .iter()
                .any(|warning| warning.starts_with("accepted session checkpoint "))
                && let Some(recorded_baseline) = plan.recorded_baseline.as_deref()
            {
                let recovery_branch = format!(
                    "aethyme/recovery/session-{}-{}",
                    plan.session_id,
                    plan.session_head.get(..12).unwrap_or(&plan.session_head)
                );
                reason.push_str(&format!(
                    "\nSafe recovery:\n\
                       1. Review `aethyme broker advanced checkpoint plan --session {}` and apply its exact digest if the plan is safe.\n\
                       2. If automatic recovery refuses an amended promoted commit, preserve it first:\n\
                          git branch {recovery_branch} {}\n\
                          git reset --hard {recorded_baseline}\n\
                          git diff --binary {recorded_baseline} {recovery_branch} | git apply --index\n\
                          git commit\n\
                          aethyme broker submit --session {}\n\
                     Never reset before creating the preservation branch.",
                    plan.session_id, plan.session_head, plan.session_id
                ));
            }
            return Err(BrokerOpError::UnsafeSubmissionPlan {
                session_id: plan.session_id,
                reason,
            });
        }

        let repo = self.repo_handle();
        if self.can_preserve_owned_merge_history(plan)? {
            return Ok(SubmissionReplay {
                history_parent: Some(plan.session_head.clone()),
                tree: repo.commit_tree_id(&plan.session_head)?,
                conflicts: Vec::new(),
                conflict_details: Vec::new(),
            });
        }
        let covering = self.covering_sync_merge(plan)?;
        let mut current = plan.integration_head.clone();
        let mut plain_history = None;
        for commit in &plan.commits {
            if commit.ownership != SubmissionCommitOwnership::SessionOwned
                || commit.integration_state != SubmissionIntegrationState::Pending
            {
                continue;
            }
            // The covering sync merge's tree already carries this commit's
            // work, merged with the integration content it synced.
            if let Some(cover) = &covering
                && cover.merge != commit.commit
                && cover.session_side.contains(&commit.commit)
            {
                continue;
            }
            // When this owned linear commit is already on the exact replay
            // tip, applying its delta produces its existing tree. The replay
            // tip is private: only the final tree and the original provenance
            // reach candidate minting.
            if let [parent] = commit.parents.as_slice()
                && *parent == current
                && *plain_history
                    .get_or_insert_with(|| repo.has_complete_unmodified_history().unwrap_or(false))
            {
                current.clone_from(&commit.commit);
                crate::phase_telemetry::add(
                    "submit_replay_exact_parent",
                    std::time::Duration::ZERO,
                );
                continue;
            }
            // A sync merge can be replayed when the other parent is already
            // present in the captured integration history: as its
            // first-parent delta, or from that parent when it covers its
            // session side (see `covering_sync_merge`). Both retain
            // merge-resolution edits without importing an unaccepted side
            // branch. Other merge shapes remain refused.
            let replayable_sync = commit.parents.len() == 2
                && repo.has_complete_unmodified_history()?
                && repo.is_ancestor_checked(&commit.parents[1], &plan.integration_head)?;
            if commit.parents.len() != 1 && !replayable_sync {
                let short_commit = commit.commit.get(..12).unwrap_or(&commit.commit);
                return Err(BrokerOpError::UnsupportedSubmissionCommit {
                    session_id: plan.session_id,
                    commit: commit.commit.clone(),
                    parent_count: commit.parents.len(),
                    recorded_baseline: plan
                        .recorded_baseline
                        .clone()
                        .unwrap_or_else(|| "<missing>".into()),
                    session_head: plan.session_head.clone(),
                    recovery_branch: format!(
                        "aethyme/recovery/session-{}-{short_commit}",
                        plan.session_id
                    ),
                });
            }
            // A covering sync merge is replayed against the integration
            // commit it merged: its delta from there is exactly the session's
            // work and merge resolutions, and integration edits made since
            // are already in `current`. Any other commit replays its
            // first-parent delta.
            let replay_base = match &covering {
                Some(cover) if cover.merge == commit.commit => {
                    crate::phase_telemetry::add(
                        "submission_replay_sync_merge_three_way",
                        std::time::Duration::ZERO,
                    );
                    &cover.integration_parent
                }
                _ => &commit.parents[0],
            };
            let simulation = repo.merge_tree_with_base(replay_base, &current, &commit.commit)?;
            if !simulation.conflicts.is_empty() {
                let mut history = self.integration_commits_touching_paths(
                    replay_base,
                    &plan.integration_head,
                    &simulation.conflicts,
                );
                // Rebasing flattens the session's sync merges, so each
                // pre-sync commit would replay against later integration
                // edits again. A conflict in a covering sync merge is
                // resolved by merging the integration head instead.
                let covering_merge = covering
                    .as_ref()
                    .is_some_and(|cover| cover.merge == commit.commit);
                let conflict_details = simulation
                    .conflicts
                    .iter()
                    .map(|path| SubmissionConflict {
                        path: path.clone(),
                        originating_commit: commit.commit.clone(),
                        ownership: commit.ownership,
                        integration_side_commits: history.remove(path).unwrap_or_default(),
                        remediation: if covering_merge {
                            format!(
                                "merge integration {} into session {}, resolve {}, commit the merge, then resubmit",
                                plan.integration_head, plan.session_id, path
                            )
                        } else {
                            format!(
                                "rebase session {} onto integration {}, resolve {} while replaying {}, then resubmit",
                                plan.session_id, plan.integration_head, path, commit.commit
                            )
                        },
                        commands: vec![
                            format!("git fetch . {}", plan.integration_head),
                            if covering_merge {
                                format!("git merge {}", plan.integration_head)
                            } else {
                                format!("git rebase {}", plan.integration_head)
                            },
                            format!("aethyme broker submit --session {}", plan.session_id),
                        ],
                    })
                    .collect();
                return Ok(SubmissionReplay {
                    history_parent: None,
                    tree: simulation.tree,
                    conflicts: simulation.conflicts,
                    conflict_details,
                });
            }
            current = repo.commit_tree(
                &simulation.tree,
                &[&current],
                &format!(
                    "chore(broker): replay {} for session {}",
                    &commit.commit[..12],
                    plan.session_id
                ),
                &crate::attribution::Attribution::broker_only(),
            )?;
        }
        Ok(SubmissionReplay {
            history_parent: None,
            tree: repo.commit_tree_id(&current)?,
            conflicts: Vec::new(),
            conflict_details: Vec::new(),
        })
    }

    /// The newest pending owned sync merge whose whole session side (every
    /// commit it reaches that its integration parent does not) is the
    /// session's own work. Replaying it against that integration parent
    /// lands what merging the session branch would, so the commits it covers
    /// are not replayed one by one: their first-parent deltas carry
    /// integration content the sync already merged, which conflicts with, or
    /// silently undoes, integration edits made after the sync.
    ///
    /// A session side that reaches inherited, ambiguous or ancestry-integrated
    /// commits, or patch-integrated commits whose integration copy the merged
    /// parent lacks, keeps the first-parent replay: replaying from the
    /// integration parent would import that work.
    fn covering_sync_merge(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<Option<CoveringSyncMerge>, BrokerOpError> {
        if !plan.commits.iter().any(|c| c.parents.len() == 2) {
            return Ok(None);
        }
        let _span = crate::phase_telemetry::span("submission_replay_covering_sync_merge");
        let repo = self.repo_handle();
        if !repo.has_complete_unmodified_history()? {
            return Ok(None);
        }
        let by_id = plan
            .commits
            .iter()
            .map(|commit| (commit.commit.as_str(), commit))
            .collect::<BTreeMap<_, _>>();
        let pending_owned = |commit: &SubmissionCommitProvenance| {
            commit.ownership == SubmissionCommitOwnership::SessionOwned
                && commit.integration_state == SubmissionIntegrationState::Pending
        };
        'merges: for merge in plan
            .commits
            .iter()
            .rev()
            .filter(|commit| commit.parents.len() == 2 && pending_owned(commit))
        {
            let integration_parent = &merge.parents[1];
            if !repo.is_ancestor_checked(integration_parent, &plan.integration_head)? {
                continue;
            }
            let session_side = repo.commits_excluding_oldest(&merge.commit, integration_parent)?;
            for id in &session_side {
                let Some(commit) = by_id.get(id.as_str()) else {
                    continue 'merges;
                };
                // Merges on the session side must themselves be sync merges:
                // any other merge shape stays refused by the ordinary replay.
                let supported_shape = match commit.parents.as_slice() {
                    [_] => true,
                    [_, synced] => repo.is_ancestor_checked(synced, &plan.integration_head)?,
                    _ => false,
                };
                let accounted = match commit.integration_state {
                    SubmissionIntegrationState::Pending => true,
                    SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity => {
                        let mut merged = !commit.matching_integration_commits.is_empty();
                        for copy in &commit.matching_integration_commits {
                            merged =
                                merged && repo.is_ancestor_checked(copy, integration_parent)?;
                        }
                        merged
                    }
                    _ => false,
                };
                let covered = commit.ownership == SubmissionCommitOwnership::SessionOwned
                    && supported_shape
                    && accounted;
                if !covered {
                    continue 'merges;
                }
            }
            return Ok(Some(CoveringSyncMerge {
                merge: merge.commit.clone(),
                integration_parent: integration_parent.clone(),
                session_side: session_side.into_iter().collect(),
            }));
        }
        Ok(None)
    }

    /// Retain a merge DAG only when its entire exclusive history is owned,
    /// pending, and based on the exact current integration. First-parent
    /// patch replay cannot preserve a merge's conflict-resolution edits.
    /// Missing, rewritten, inherited or patch-equivalent provenance keeps
    /// using the existing replay/refusal path instead of importing history.
    fn can_preserve_owned_merge_history(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<bool, BrokerOpError> {
        if !plan.commits.iter().any(|c| c.parents.len() == 2) {
            return Ok(false);
        }
        let repo = self.repo_handle();
        let Some(baseline) = plan.recorded_baseline.as_deref() else {
            return Ok(false);
        };
        if !plan.safe
            || !repo.has_complete_unmodified_history()?
            || !repo.is_ancestor_checked(baseline, &plan.integration_head)?
            || !repo.is_ancestor_checked(baseline, &plan.session_head)?
            || !repo.is_ancestor_checked(&plan.integration_head, &plan.session_head)?
        {
            return Ok(false);
        }
        let carried = repo
            .commits_excluding_oldest(&plan.session_head, &plan.integration_head)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let pending = plan.pending_owned_commit_ids();
        if carried.is_empty()
            || pending.len() != carried.len()
            || pending.into_iter().collect::<BTreeSet<_>>() != carried
        {
            return Ok(false);
        }
        let mut has_merge = false;
        for commit in plan.commits.iter().filter(|c| carried.contains(&c.commit)) {
            let parents = repo.commit_parents(&commit.commit)?;
            if parents != commit.parents || !(1..=2).contains(&parents.len()) {
                return Ok(false);
            }
            has_merge |= parents.len() == 2;
        }
        Ok(has_merge)
    }

    pub(crate) fn validate_submission_plan(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<(), BrokerOpError> {
        self.replay_submission_plan(plan).map(|_| ())
    }

    /// Integration-side commits that touched each conflicting path, for the
    /// conflict report only: best effort, bounded, never blocking `submit`.
    fn integration_commits_touching_paths(
        &self,
        session_parent: &str,
        integration_head: &str,
        paths: &[String],
    ) -> std::collections::BTreeMap<String, Vec<String>> {
        let _span = crate::phase_telemetry::span("submission_conflict_history");
        let repo = self.repo_handle();
        let Ok(base) = repo.merge_base(session_parent, integration_head) else {
            return Default::default();
        };
        match repo.first_parent_commits_touching_paths(
            &base,
            integration_head,
            paths,
            CONFLICT_HISTORY_MAX_COMMITS,
            CONFLICT_HISTORY_PER_PATH,
            CONFLICT_HISTORY_BUDGET,
        ) {
            Ok(found) => found,
            Err(_) => {
                crate::phase_telemetry::add(
                    "submission_conflict_history_unavailable",
                    std::time::Duration::ZERO,
                );
                Default::default()
            }
        }
    }

    pub(crate) fn build_submission_plan(
        &self,
        session: &crate::types::Session,
        session_head: &str,
        integration_head: &str,
    ) -> Result<SubmissionPlan, BrokerOpError> {
        let repo = self.repo_handle();
        let crate::submission_ownership::OwnershipCheckpoint {
            accepted: accepted_checkpoint,
            repaired: repaired_checkpoint,
            selected: selected_checkpoint,
        } = crate::submission_ownership::OwnershipCheckpoint::select(repo, session, session_head);
        let Some(recorded_baseline) = selected_checkpoint else {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: None,
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: Vec::new(),
                merged_tree_paths: Vec::new(),
                warnings: vec![
                    "session has no recorded baseline; commit ownership is ambiguous".into(),
                ],
            });
        };

        let mut warnings = Vec::new();
        if let (Some(accepted), Some(repaired)) = (accepted_checkpoint, repaired_checkpoint) {
            warnings.push(format!(
                "accepted session checkpoint {accepted} was rewritten by broker repair; ownership resumes from the broker-recorded repair baseline {repaired}"
            ));
        }
        // Reuse the exact exclusive walk when it is needed for both inherited
        // ownership and the later ancestry membership check. This cache is
        // local to this plan and these captured head OIDs; a later plan build
        // performs its own walk. Keep the ownership use strict (`?`) and the
        // later-only use best-effort with its existing ancestry fallback.
        let mut outside_integration: Option<BTreeSet<String>> = None;
        let (owned, inherited) = if repo.is_ancestor(recorded_baseline, session_head) {
            let owned = repo.commits_between_oldest(recorded_baseline, session_head)?;
            let inherited = if accepted_checkpoint.is_some() {
                // The checkpoint and everything before it already passed
                // promotion. A replayed integration commit commonly has a
                // different SHA, so ancestry alone must not reintroduce that
                // proven contribution as inherited work.
                Vec::new()
            } else {
                let owned_set = owned.iter().cloned().collect::<BTreeSet<_>>();
                let outside = repo.commits_excluding_oldest(session_head, integration_head)?;
                outside_integration = Some(outside.iter().cloned().collect());
                outside
                    .into_iter()
                    .filter(|commit| !owned_set.contains(commit))
                    .collect::<Vec<_>>()
            };
            (owned, inherited)
        } else if accepted_checkpoint.is_some() {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: Some(recorded_baseline.to_string()),
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: repo
                    .commits_excluding_oldest(session_head, integration_head)?
                    .into_iter()
                    .map(|commit| {
                        let parents = repo.commit_parents(&commit)?;
                        Ok(SubmissionCommitProvenance {
                            commit,
                            parents,
                            ownership: SubmissionCommitOwnership::Ambiguous,
                            integration_state: SubmissionIntegrationState::Ambiguous,
                            patch_id: None,
                            matching_integration_commits: Vec::new(),
                        })
                    })
                    .collect::<Result<Vec<_>, BrokerOpError>>()?,
                merged_tree_paths: Vec::new(),
                warnings: vec![format!(
                    "accepted session checkpoint {recorded_baseline} is not an ancestor of session HEAD {session_head}; follow-up ownership must remain {recorded_baseline}..{session_head}, so integration HEAD {integration_head} cannot replace it as the ownership boundary"
                )],
            });
        } else if repo.is_ancestor(integration_head, session_head) {
            warnings.push(format!(
                "recorded baseline {recorded_baseline} was rewritten; ownership uses the unambiguous rebased range {integration_head}..{session_head}"
            ));
            (
                repo.commits_between_oldest(integration_head, session_head)?,
                Vec::new(),
            )
        } else {
            return Ok(SubmissionPlan {
                session_id: session.id,
                recorded_baseline: Some(recorded_baseline.to_string()),
                session_head: session_head.to_string(),
                integration_head: integration_head.to_string(),
                safe: false,
                commits: repo
                    .commits_excluding_oldest(session_head, integration_head)?
                    .into_iter()
                    .map(|commit| {
                        let parents = repo.commit_parents(&commit)?;
                        Ok(SubmissionCommitProvenance {
                            commit,
                            parents,
                            ownership: SubmissionCommitOwnership::Ambiguous,
                            integration_state: SubmissionIntegrationState::Ambiguous,
                            patch_id: None,
                            matching_integration_commits: Vec::new(),
                        })
                    })
                    .collect::<Result<Vec<_>, BrokerOpError>>()?,
                merged_tree_paths: Vec::new(),
                warnings: vec![format!(
                    "recorded baseline {recorded_baseline} is not an ancestor of session HEAD {session_head}; commit ownership is ambiguous"
                )],
            });
        };

        // Every question below is asked of the whole commit list at once:
        // asking it once per commit spawned several git processes each, and
        // a session cut from a main far ahead of integration carries every
        // commit of that drift, so submit grew to 45 minutes (#463).
        let ordered = inherited
            .into_iter()
            .map(|commit| {
                (
                    commit,
                    SubmissionCommitOwnership::InheritedFromRecordedBaseline,
                )
            })
            .chain(
                owned
                    .into_iter()
                    .map(|commit| (commit, SubmissionCommitOwnership::SessionOwned)),
            )
            .collect::<Vec<_>>();
        let names = ordered
            .iter()
            .map(|(commit, _)| commit.clone())
            .collect::<Vec<_>>();
        let shapes = repo.commit_shapes(&names)?;
        let patch_ids = repo.first_parent_patch_ids(&with_parent(&names, &shapes))?;

        // Integration patch identities can affect provenance only for a
        // session commit that has a patch identity. Root and empty-diff
        // commits have none, so avoid walking and hashing integration history
        // when the session has no patch identities to compare. Ancestry and
        // exact-merge classification below still runs for every session.
        let mut integration_by_patch: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if !patch_ids.is_empty() {
            let integration_candidates =
                repo.first_parent_commits_excluding_oldest(integration_head, recorded_baseline)?;
            // The session batch commonly already contains commits shared with
            // integration. Reuse their exact object-identity results so an
            // overlapping first-parent history is not diffed twice. Keep
            // scanning every integration candidate absent from the session
            // batch: patch-equivalent commits still populate the public match
            // list even when ancestry already proves a session commit is integrated.
            let unseen_candidates = integration_candidates
                .iter()
                .filter(|commit| !shapes.contains_key(*commit))
                .cloned()
                .collect::<Vec<_>>();
            let candidate_shapes = repo.commit_shapes(&unseen_candidates)?;
            let candidate_patch_ids =
                repo.first_parent_patch_ids(&with_parent(&unseen_candidates, &candidate_shapes))?;
            for commit in integration_candidates {
                if let Some(patch_id) = patch_ids
                    .get(&commit)
                    .or_else(|| candidate_patch_ids.get(&commit))
                {
                    integration_by_patch
                        .entry(patch_id.clone())
                        .or_default()
                        .push(commit);
                }
            }
        }

        // Each commit here, and each parent of one, is reachable from the
        // session HEAD, so it is an ancestor of integration exactly when it
        // is not among the commits the session HEAD has and integration
        // lacks. One rev-list answers that for all of them; if it cannot run,
        // ask per commit as before.
        let outside_integration = outside_integration.or_else(|| {
            repo.commits_excluding_oldest(session_head, integration_head)
                .ok()
                .map(|commits| commits.into_iter().collect::<BTreeSet<_>>())
        });
        let reaches_integration = |commit: &str| match &outside_integration {
            Some(outside) => !outside.contains(commit),
            None => repo.is_ancestor(commit, integration_head),
        };
        let synced_second_parents = shapes
            .values()
            .filter(|shape| shape.parents.len() == 2 && reaches_integration(&shape.parents[1]))
            .map(|shape| shape.parents[1].clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let second_parent_shapes = repo.commit_shapes(&synced_second_parents)?;

        let mut commits = Vec::with_capacity(ordered.len());
        for (commit, ownership) in ordered {
            let shape = &shapes[&commit];
            let parents = shape.parents.clone();
            let patch_id = patch_ids.get(&commit).cloned();
            let matching_integration_commits = patch_id
                .as_ref()
                .and_then(|patch| integration_by_patch.get(patch))
                .cloned()
                .unwrap_or_default();
            let exact_integration_sync = parents.len() == 2
                && second_parent_shapes
                    .get(&parents[1])
                    .is_some_and(|second| second.tree == shape.tree);
            let integration_state = if reaches_integration(&commit) || exact_integration_sync {
                SubmissionIntegrationState::AlreadyIntegratedByAncestry
            } else {
                match matching_integration_commits.len() {
                    0 => SubmissionIntegrationState::Pending,
                    1 => SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity,
                    _ => SubmissionIntegrationState::Ambiguous,
                }
            };
            commits.push(SubmissionCommitProvenance {
                commit,
                parents,
                ownership,
                integration_state,
                patch_id,
                matching_integration_commits,
            });
        }

        let ambiguous = commits.iter().any(|commit| {
            commit.ownership == SubmissionCommitOwnership::Ambiguous
                || commit.integration_state == SubmissionIntegrationState::Ambiguous
        });
        if ambiguous {
            warnings.push(
                "one or more commits have ambiguous provenance; normalized replay must refuse this plan"
                    .into(),
            );
        }
        Ok(SubmissionPlan {
            session_id: session.id,
            recorded_baseline: Some(recorded_baseline.to_string()),
            session_head: session_head.to_string(),
            integration_head: integration_head.to_string(),
            safe: !ambiguous,
            commits,
            merged_tree_paths: Vec::new(),
            warnings,
        })
    }

    pub(crate) fn queue_entry(&mut self, entry_id: i64) -> Result<MergeQueueEntry, BrokerOpError> {
        self.store()
            .merge_queue()?
            .into_iter()
            .find(|e| e.id == entry_id)
            .ok_or(crate::BrokerError::SessionNotFound(entry_id).into())
    }

    /// Sessions (other than `submitter`) holding active leases on any of
    /// the conflicted paths — the "who am I fighting with" signal.
    fn blocking_sessions(
        &mut self,
        submitter: i64,
        conflicts: &[String],
    ) -> Result<Vec<i64>, BrokerOpError> {
        let leases = self.store().active_leases()?;
        let mut blocking: Vec<i64> = leases
            .iter()
            .filter(|lease| lease.session_id != submitter)
            .filter(|lease| {
                conflicts.iter().any(|conflict| {
                    conflict == &lease.path
                        || (lease.path.ends_with('/') && conflict.starts_with(&lease.path))
                })
            })
            .map(|lease| lease.session_id)
            .collect();
        blocking.sort_unstable();
        blocking.dedup();
        Ok(blocking)
    }
}

/// A sync merge replayed in one step for every commit on its session side.
struct CoveringSyncMerge {
    merge: String,
    integration_parent: String,
    session_side: BTreeSet<String>,
}

/// The commits in `commits` that have a parent, in order: a root commit has
/// no first-parent diff, and so no patch id.
fn with_parent(
    commits: &[String],
    shapes: &BTreeMap<String, crate::git::CommitShape>,
) -> Vec<String> {
    commits
        .iter()
        .filter(|commit| {
            shapes
                .get(*commit)
                .is_some_and(|shape| !shape.parents.is_empty())
        })
        .cloned()
        .collect()
}

fn submission_planning_failure_class(error: &BrokerOpError) -> &'static str {
    match error {
        BrokerOpError::UnsafeSubmissionPlan { .. } => "unsafe_provenance",
        BrokerOpError::UnsupportedSubmissionCommit { .. } => "unsupported_commit_shape",
        _ => "planning_error",
    }
}

/// The agent-facing conflict message (#21): machine- and human-readable,
/// dropped into the session's worktree. The Aethyme-generated AGENTS.md
/// can point agents at this path; no vendor-specific injection.
impl Broker {
    /// The commit a session's own changes should be measured against:
    /// [`session_baseline`], its merge-base with the fetched default branch
    /// or, in a promoting repository, with integration. Unlike the stored
    /// adoption-time `diff_base`, this self-heals after a conflict-rebase
    /// (#41): promoted commits brought in by the rebase move into the
    /// common ancestry instead of inflating the session's apparent diff
    /// (the phantom-lease symptom). Read-only — never refreshes the
    /// integration branch.
    pub fn session_change_base(&mut self, session_checkout: &GitRepo) -> Option<String> {
        session_baseline(session_checkout, &self.baseline_refs())
    }

    /// The refs [`session_baseline`] reads, resolved once for a pass over
    /// many sessions.
    pub(crate) fn baseline_refs(&self) -> BaselineRefs {
        BaselineRefs::resolve(self.repo_handle(), &self.main_root_path())
    }

    /// The integration branch's current commit, without creating or
    /// refreshing the branch (read-only, unlike [`Self::integration_head`]).
    /// Invariant across sessions — resolve once and reuse when deriving
    /// change bases in a loop (`refresh_leases` did this per session,
    /// the dominant redundant git call in `broker status`).
    pub(crate) fn integration_tip(&self) -> Option<String> {
        let branch = PromoteConfig::load(&self.main_root_path()).branch;
        self.repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
    }

    /// Resolve the integration view without creating or fast-forwarding its
    /// ref. Before the first promotion, a snapshot reports main as the
    /// effective integration base while leaving the ref absent.
    pub(crate) fn integration_head_snapshot(&self) -> Result<(String, String), BrokerOpError> {
        let branch = PromoteConfig::load(&self.main_root_path()).branch;
        let commit = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
            .map(Ok)
            .unwrap_or_else(|| self.repo_handle().head_commit())?;
        Ok((branch, commit))
    }
}

/// Remove a stale action-required drop once the session's work verifies
/// (#41 follow-on, reported by agent A4: the file survived success with
/// outdated blocking info). Best-effort — the worktree may be gone.
fn clear_action_required(worktree: &Path) {
    let _ = std::fs::remove_file(worktree.join(ACTION_REQUIRED_RELPATH));
}

fn write_action_required(
    worktree: &Path,
    entry: &MergeQueueEntry,
    conflicts: &[SubmissionConflict],
    blocking: &[i64],
    base: &str,
) {
    let blocking_note = if blocking.is_empty() {
        "No live session currently holds leases on these paths.".to_string()
    } else {
        format!(
            "Blocking session(s): {} — coordinate, or wait for their pull requests to merge.",
            blocking
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let body = format!(
        "# Broker: action required — merge conflict\n\n\
         Your submission (commit `{head}`) conflicts with its verification\n\
         base (`{base}`) and was rejected before any CI ran.\n\n\
         Conflicting files:\n{files}\n\n{blocking_note}\n\n\
         To resolve, in this worktree:\n\n\
         1. `git fetch . {base}` (the base is a local commit; no network)\n\
         2. `git rebase {base}` and resolve the conflicts above\n\
            (headless agents: if the rebase pauses, continue with\n\
            `GIT_EDITOR=true git rebase --continue` — never rely on an\n\
            interactive editor)\n\
         3. resubmit: `aethyme broker submit --session {session}`\n\n\
         This file is regenerated on each conflicted submission; it is\n\
         gitignored broker state (delete freely).\n",
        head = entry.head_commit,
        base = base,
        files = conflicts
            .iter()
            .map(|conflict| {
                let integration = if conflict.integration_side_commits.is_empty() {
                    "unknown".to_string()
                } else {
                    conflict.integration_side_commits.join(", ")
                };
                format!(
                    "- `{path}` — session commit `{origin}` ({ownership}); integration commit(s): {integration}",
                    path = conflict.path,
                    origin = conflict.originating_commit,
                    ownership = conflict.ownership.as_str(),
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        blocking_note = blocking_note,
        session = entry.session_id,
    );
    // The queue entry already records the conflict; this file is how the
    // agent learns of it, so a failed write is reported rather than dropped.
    let path = worktree.join(ACTION_REQUIRED_RELPATH);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, body));
    crate::warn_unrecorded(&format!("write {}", path.display()), written);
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
