//! Routing a requested review to whatever will actually perform it.
//!
//! [`crate::review_trigger`] decides that a review is owed. It says nothing
//! about who does it, and that is the part a repository most wants to choose:
//! the same `security` dimension might be a Chau7 agent here, a mention of a
//! provider bot there, and on a repository with a thorough CI pipeline nothing
//! at all -- recorded, and left to the checks that already run.
//!
//! Three backends, one router:
//!
//! - [`ReviewBackend::Chau7`] spawns a terminal agent in a workspace of its own.
//! - [`ReviewBackend::ProviderComment`] mentions a bot on the pull request.
//! - [`ReviewBackend::Record`] writes the record and stops.
//!
//! `Record` is not a null option. A missed review is survivable precisely
//! because CI still runs, so a repository that wants the record and the labels
//! without paying for a second reviewer can have exactly that, and every other
//! part of this system behaves identically.
//!
//! **Concurrency is bounded here rather than by the backend.** A pull request
//! that opens with four eligible dimensions would otherwise spawn four agents
//! at once, and a busy afternoon would spawn as many as the triggers produced.
//! [`ReviewRoute::max_concurrent`] is a slot count, checked against observed
//! state rather than a counter, so a crashed dispatcher cannot leak slots: the
//! tabs either exist or they do not.
//!
//! As elsewhere in this area, nothing here performs anything. The output is a
//! [`ReviewDispatchAction`] an adapter executes.

use crate::chau7_tabs::{Chau7Tab, workspace_tab_ids};
use crate::review_execution::Chau7Teardown;
use crate::review_ledger::{RefusalClass, ReviewRequest};
use crate::review_report::ReviewReportingPolicy;
use crate::review_trigger::ReviewType;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod defaults;
mod dispatch;
mod policy;
mod prompt;
mod routes;
mod routing_defaults;
mod sandbox;
mod workspaces;

use defaults::default_max_concurrent;
use defaults::default_routing_schema_version;
use defaults::default_stale_after_minutes;
pub use dispatch::dispatch_review;
use dispatch::sanitize_segment;
pub use prompt::review_prompt;
use routing_defaults::default_workspace_root;
pub use workspaces::finished_workspaces;

/// Current shape of the `[review.routing]` table.
pub const REVIEW_ROUTING_SCHEMA_VERSION: u32 = 1;

/// Who performs a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewBackend {
    /// Spawn a Chau7 terminal agent in its own workspace.
    Chau7,
    /// Mention a review bot on the pull request and let it answer there.
    ProviderComment,
    /// Record the request and perform nothing.
    Record,
}

/// How one review type is performed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRoute {
    pub backend: ReviewBackend,
    /// Who to mention, for [`ReviewBackend::ProviderComment`]. Stored without
    /// the `@` so a repository can name a bot the same way `gh` prints it.
    #[serde(default)]
    pub mention: Option<String>,
    /// Extra instruction appended to the generated prompt. The generated part
    /// is not replaceable: a prompt that omitted the pull request number would
    /// send an agent to review nothing, which is a failure no operator would
    /// see until they read the transcript.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Reviews of this type that may be in flight at once across the
    /// repository. `0` means unbounded.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
    /// Where this review goes when its own backend refuses, keyed by why.
    ///
    /// Empty by default, and that is the whole safety story: a repository that
    /// declares nothing keeps exactly today's behaviour. An edge here is an
    /// operator saying "when the provider is spent, this dimension is worth
    /// paying a local agent for" -- a sentence only they can say, because only
    /// they know what that compute costs them (#175).
    ///
    /// Consulted only for a *classified* refusal. An `unknown` refusal is a
    /// scrape the classifier could not read, and spending an agent slot on a
    /// guess is the one outcome worse than leaving the gate stated-but-unclear.
    #[serde(default)]
    pub on_refusal: BTreeMap<RefusalClass, ReviewFallback>,
    /// How long an unfinished review of this type may hold a slot before the
    /// router gives up on it and asks again. `0` means never.
    ///
    /// This is the companion to `max_concurrent` and exists because of it. A
    /// slot is released by whoever reports the outcome, and nothing guarantees
    /// anyone does: a Chau7 tab can be closed, an adapter can crash, a review
    /// bot can be uninstalled mid-review. Without a window those slots are
    /// gone for good, and the repository dispatches `max_concurrent` reviews of
    /// this type and then silently stops dispatching any.
    ///
    /// Long enough that a slow review is not interrupted, short enough that a
    /// dead one is not waited on for a working day.
    #[serde(default = "default_stale_after_minutes")]
    pub stale_after_minutes: u32,
}

/// Where a review goes when its declared backend refuses.
///
/// Deliberately not a [`ReviewRoute`]: a fallback has no fallback of its own.
/// Making that a property of the type rather than a depth check means no
/// configuration can describe a chain, so nothing has to decide at runtime
/// where to cut one off. One hop is also all the problem needs -- the point is
/// an escape hatch from a spent provider, not a cascade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFallback {
    pub backend: ReviewBackend,
    /// Who to mention, for [`ReviewBackend::ProviderComment`].
    #[serde(default)]
    pub mention: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    /// Slot count for the fallback, independent of the route's own.
    ///
    /// Separate because the backends are not interchangeable in cost: two
    /// concurrent provider mentions are two comments, and two concurrent
    /// Chau7 reviews are two agents on the operator's machine. A fallback that
    /// inherited the provider's slot count would inherit a number chosen for
    /// the cheap case.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
    #[serde(default = "default_stale_after_minutes")]
    pub stale_after_minutes: u32,
}

/// The `[review.routing]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRoutingPolicy {
    #[serde(default = "default_routing_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub enabled: bool,
    /// Directory under which each review's workspace is created. Relative
    /// paths resolve against the repository root.
    #[serde(default = "default_workspace_root")]
    pub workspace_root: String,
    /// Route for a type with no entry in `route`.
    #[serde(default)]
    pub default_route: ReviewRoute,
    #[serde(default)]
    pub route: BTreeMap<ReviewType, ReviewRoute>,
}

/// Why a routing policy could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ReviewRoutingError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid {path}: {source}")]
    Parse {
        path: String,
        source: toml::de::Error,
    },
    /// The configuration is ambiguous (two format twins) or invalid YAML.
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
    #[error(
        "{path}: review.routing schema_version {found} is newer than this broker understands \
         ({supported}); upgrade aethyme or pin the policy"
    )]
    UnsupportedSchema {
        path: String,
        found: u32,
        supported: u32,
    },
    #[error("{path}: review.routing route {review_type:?} uses provider_comment without `mention`")]
    MentionRequired { path: String, review_type: String },
    #[error(
        "{path}: review.routing route {review_type:?} falls back to the same backend it is          escaping on {class:?}; a fallback must differ from the route that refused"
    )]
    FallbackIsNoOp {
        path: String,
        review_type: String,
        class: String,
    },
}

// ---------------------------------------------------------------------------
// Decisions
// ---------------------------------------------------------------------------

/// One review already in flight, as observed rather than as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightReview {
    pub review_type: ReviewType,
    pub pull_request: i64,
}

/// What to do about one requested review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ReviewDispatchAction {
    /// Start a Chau7 tab in `workspace` and send it `prompt`.
    ///
    /// The caller is responsible for `workspace` existing and holding a
    /// checkout of the pull request's head; this decides only that it should.
    SpawnChau7Review {
        review_type: ReviewType,
        pull_request: i64,
        workspace: String,
        prompt: String,
        /// How the adapter must start the reviewer: no credentials that can
        /// write to GitHub or push, and an outbox for the pull request's data
        /// and the review it writes. Boxed only for the enum's size.
        sandbox: Box<ReviewerSandbox>,
    },
    /// Ask a bot for the review by mentioning it on the pull request.
    MentionOnPullRequest {
        review_type: ReviewType,
        pull_request: i64,
        body: String,
    },
    /// Record the request; perform nothing.
    RecordOnly {
        review_type: ReviewType,
        why: String,
    },
    /// Cannot start now. The next tick reconsiders.
    Defer {
        review_type: ReviewType,
        why: String,
    },
}

// ---------------------------------------------------------------------------
// The reviewer's sandbox
// ---------------------------------------------------------------------------

/// Credential-bearing variables a reviewer never inherits.
///
/// A reviewer reads a diff somebody else wrote -- a fork's, in the worst case --
/// and anything in that diff is input to an agent. "Do not push" in the prompt
/// is an instruction, and an injected instruction can countermand it. What an
/// injected instruction cannot do is use a token the process does not have.
pub const REVIEWER_SCRUBBED_ENV: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "SSH_AUTH_SOCK",
];

/// The pull request's diff, written by the adapter before the reviewer starts.
pub const REVIEW_DIFF_FILE: &str = "pr.diff";

/// `gh pr view --json` metadata, written by the adapter alongside the diff.
pub const REVIEW_METADATA_FILE: &str = "pr.json";

/// The review body the reviewer writes and the adapter posts.
pub const REVIEW_BODY_FILE: &str = "review.md";

/// Present when the reviewer wants the review posted as `--request-changes`.
pub const REVIEW_REQUEST_CHANGES_MARKER: &str = "request-changes";

/// The empty directory `GH_CONFIG_DIR` names, so `gh` finds no stored login.
pub const REVIEW_GH_CONFIG_DIR: &str = "gh-config";

/// How a Chau7 reviewer is started, and where its input and output live.
///
/// The reviewer used to fetch the diff with `gh pr diff` and post its own
/// review, so it ran with the operator's GitHub login -- a login that can also
/// push, comment on any repository, and read private ones. It now needs none of
/// that: the adapter, which runs as the operator anyway, fetches the pull
/// request into [`Self::outbox`] before the spawn and posts
/// [`Self::body_file`] through `aethyme broker advanced gh` after the row settles. The
/// reviewer reads files and writes one.
///
/// The outbox is a sibling of the workspace rather than a directory inside it:
/// the workspace is a checkout of the head under review, and a file written
/// there is an edit to the branch as far as `git status` is concerned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewerSandbox {
    pub outbox: String,
    pub diff_file: String,
    pub metadata_file: String,
    pub body_file: String,
    pub request_changes_marker: String,
    /// Must exist and be empty when the reviewer starts; the adapter creates it.
    pub gh_config_dir: String,
    /// Unset in the reviewer's environment.
    pub env_remove: Vec<String>,
    /// Set in the reviewer's environment, in this order.
    pub env_set: Vec<(String, String)>,
    /// `env` argv applying both lists. The adapter prepends it to the agent
    /// command, because a Chau7 tab starts from the operator's login shell and
    /// does not inherit the adapter's environment -- scrubbing the adapter's
    /// own would change nothing the reviewer sees.
    pub command_prefix: Vec<String>,
}

impl From<aethyme_config::ConfigSourceError> for ReviewRoutingError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_ledger::ReviewRequestState;

    fn tab(id: &str, cwd: &str) -> Chau7Tab {
        Chau7Tab {
            tab_id: id.into(),
            tab_name: Some(format!("tab {id}")),
            cwd: Some(cwd.into()),
            repo_root: Some(cwd.into()),
            repo_name: Some("Aethyme".into()),
            git_branch: None,
            ai_provider: Some("claude".into()),
            status: Some("idle".into()),
            is_mcp_controlled: Some(true),
        }
    }

    fn chau7_policy() -> ReviewRoutingPolicy {
        ReviewRoutingPolicy {
            enabled: true,
            default_route: ReviewRoute {
                backend: ReviewBackend::Chau7,
                ..ReviewRoute::default()
            },
            ..Default::default()
        }
    }

    fn dispatch(
        policy: &ReviewRoutingPolicy,
        tabs: &[Chau7Tab],
        in_flight: &[InFlightReview],
    ) -> ReviewDispatchAction {
        dispatch_after(policy, tabs, in_flight, None)
    }

    fn dispatch_after(
        policy: &ReviewRoutingPolicy,
        tabs: &[Chau7Tab],
        in_flight: &[InFlightReview],
        refused: Option<RefusalClass>,
    ) -> ReviewDispatchAction {
        dispatch_review(
            policy,
            &ReviewReportingPolicy::default(),
            Path::new("/repo"),
            "o/r",
            "security",
            42,
            "abc123",
            tabs,
            in_flight,
            refused,
        )
    }

    // -- opt-in ------------------------------------------------------------

    #[test]
    fn a_disabled_policy_records_rather_than_doing_nothing() {
        // The distinction that makes disabling safe: the record still exists,
        // so turning routing on later does not reveal a gap in the history.
        let mut off = chau7_policy();
        off.enabled = false;
        assert!(matches!(
            dispatch(&off, &[], &[]),
            ReviewDispatchAction::RecordOnly { .. }
        ));
    }

    #[test]
    fn an_unconfigured_type_records_rather_than_spawning() {
        let policy = ReviewRoutingPolicy {
            enabled: true,
            ..Default::default()
        };
        assert!(matches!(
            dispatch(&policy, &[], &[]),
            ReviewDispatchAction::RecordOnly { .. }
        ));
    }

    // -- chau7 -------------------------------------------------------------

    #[test]
    fn a_chau7_route_spawns_into_a_workspace_derived_from_the_pull_request() {
        match dispatch(&chau7_policy(), &[], &[]) {
            ReviewDispatchAction::SpawnChau7Review {
                workspace, prompt, ..
            } => {
                assert_eq!(workspace, "/repo/.aethyme/reviews/pr-42/security");
                assert!(prompt.contains("#42") && prompt.contains("security"));
                // The diff comes from the outbox, not from a `gh` the reviewer
                // no longer has credentials for.
                assert!(
                    prompt.contains("/repo/.aethyme/reviews/pr-42/security.review/pr.diff"),
                    "{prompt}"
                );
                assert!(!prompt.contains("gh pr diff"), "{prompt}");
                // A reviewer with a checkout can commit, and a review that
                // edited the branch is no longer a review.
                assert!(prompt.contains("Do not commit"));
            }
            other => panic!("expected a spawn, got {other:?}"),
        }
    }

    #[test]
    fn a_tab_already_in_the_workspace_defers_instead_of_spawning_a_second() {
        // The workspace path is the identity of an in-flight review, so this
        // stays correct across a dispatcher restart with nothing persisted.
        let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
        match dispatch(&chau7_policy(), &tabs, &[]) {
            ReviewDispatchAction::Defer { why, .. } => {
                // The claim is occupancy, not activity. A tab whose reviewer
                // posted an hour ago is indistinguishable from a working one
                // here, and saying "a review is already running" about the
                // first sends an operator looking for a reviewer that is not
                // there.
                assert!(why.contains("occupies"), "{why}");
                assert!(
                    !why.contains("already running"),
                    "the tab list cannot support that claim: {why}"
                );
            }
            other => panic!("expected a defer, got {other:?}"),
        }
    }

    // -- reclaiming a finished reviewer's workspace -------------------------

    fn row(id: i64, review_type: &str, head: &str, state: ReviewRequestState) -> ReviewRequest {
        ReviewRequest {
            id,
            repository: "o/r".into(),
            pr_number: 42,
            review_type: review_type.into(),
            head_commit: head.into(),
            requested_for_commit: Some(head.into()),
            base_commit: None,
            backend: "chau7".into(),
            trigger: None,
            state,
            detail: None,
            requested_at: Some(0),
            completed_at: None,
            completed_for_commit: None,
            verdict: None,
            reviewer: None,
            updated_at: 0,
        }
    }

    fn reclaim(rows: &[ReviewRequest], tabs: &[Chau7Tab]) -> Vec<Chau7Teardown> {
        finished_workspaces(&chau7_policy(), Path::new("/repo"), 42, rows, tabs)
    }

    /// The defect this whole path exists for. A reviewer that posted and
    /// reported `satisfied` left its shell sitting at a prompt, the workspace
    /// stayed occupied, and every later security review of #42 deferred --
    /// until `stale_after_minutes` filed the finished review as `abandoned`.
    #[test]
    fn a_settled_review_whose_tab_is_still_open_is_reclaimed() {
        let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
        let teardown = reclaim(
            &[row(1, "security", "abc123", ReviewRequestState::Satisfied)],
            &tabs,
        );
        assert_eq!(teardown.len(), 1);
        assert_eq!(teardown[0].review_type, "security");
        assert_eq!(teardown[0].tab_ids, vec!["tab_9".to_string()]);
        assert_eq!(
            teardown[0].workspace,
            "/repo/.aethyme/reviews/pr-42/security"
        );
    }

    /// Every way a review can end, because the question is "is anyone still
    /// using this workspace" and all three answer it the same way. `Failed`
    /// and `Abandoned` especially: those are the tabs most likely to be
    /// stranded, since nothing about them was ever tidy.
    #[test]
    fn every_settled_state_releases_the_workspace() {
        for state in [
            ReviewRequestState::Satisfied,
            ReviewRequestState::Failed,
            ReviewRequestState::Recorded,
            ReviewRequestState::Abandoned,
        ] {
            let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
            assert_eq!(
                reclaim(&[row(1, "security", "abc123", state)], &tabs).len(),
                1,
                "{} should release the workspace",
                state.label()
            );
        }
    }

    /// The check that keeps this from being a bug worse than the one it fixes:
    /// closing the tab of a reviewer that is still reading is a review
    /// destroyed with no trace, and the ledger row would still say `running`.
    #[test]
    fn a_live_review_is_never_reclaimed() {
        for state in [ReviewRequestState::Requested, ReviewRequestState::Running] {
            let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
            assert!(
                reclaim(&[row(1, "security", "abc123", state)], &tabs).is_empty(),
                "{} must hold its workspace",
                state.label()
            );
        }
    }

    /// A workspace outlives any one head, so the question has to be asked of
    /// the dimension. Three settled rows from earlier pushes do not mean the
    /// reviewer currently reading the fourth head may be shut down.
    #[test]
    fn an_older_heads_settled_row_does_not_reclaim_a_live_reviewer() {
        let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
        let rows = vec![
            row(1, "security", "aaa", ReviewRequestState::Satisfied),
            row(2, "security", "bbb", ReviewRequestState::Abandoned),
            row(3, "security", "ccc", ReviewRequestState::Running),
        ];
        assert!(
            reclaim(&rows, &tabs).is_empty(),
            "the running reviewer on head ccc is still using that workspace"
        );
    }

    /// Each dimension has its own workspace, so settling one says nothing
    /// about the other. Getting this wrong would close the code reviewer's tab
    /// the moment the security reviewer finished.
    #[test]
    fn one_dimension_settling_does_not_reclaim_another() {
        let tabs = vec![
            tab("tab_9", "/repo/.aethyme/reviews/pr-42/security"),
            tab("tab_10", "/repo/.aethyme/reviews/pr-42/code"),
        ];
        let rows = vec![
            row(1, "security", "abc", ReviewRequestState::Satisfied),
            row(2, "code", "abc", ReviewRequestState::Running),
        ];
        let teardown = reclaim(&rows, &tabs);
        assert_eq!(teardown.len(), 1);
        assert_eq!(teardown[0].review_type, "security");
        assert_eq!(teardown[0].tab_ids, vec!["tab_9".to_string()]);
    }

    /// Nothing to close is not a teardown. Emitting one would make every tick
    /// after a review hand the adapter a `tab_close` for a tab that is not
    /// there, and an adapter that treats that as an error would then fail
    /// forever on a pull request nobody is reviewing.
    #[test]
    fn a_settled_review_with_no_tab_plans_nothing() {
        assert!(
            reclaim(
                &[row(1, "security", "abc123", ReviewRequestState::Satisfied)],
                &[]
            )
            .is_empty()
        );
    }

    /// Two tabs in one workspace is not the expected shape, but closing only
    /// the first would leave it occupied and the defer permanent -- which is
    /// the exact failure this function exists to end.
    #[test]
    fn every_tab_in_a_reclaimed_workspace_is_closed() {
        let tabs = vec![
            tab("tab_9", "/repo/.aethyme/reviews/pr-42/security"),
            tab("tab_11", "/repo/.aethyme/reviews/pr-42/security"),
        ];
        let teardown = reclaim(
            &[row(1, "security", "abc", ReviewRequestState::Satisfied)],
            &tabs,
        );
        assert_eq!(teardown.len(), 1);
        assert_eq!(
            teardown[0].tab_ids,
            vec!["tab_9".to_string(), "tab_11".to_string()]
        );
    }

    /// A pull request's rows decide only that pull request's workspaces. The
    /// path is derived from the number passed in, so a row that belongs to a
    /// neighbour must not be allowed to name a workspace it does not own.
    #[test]
    fn another_pull_requests_row_reclaims_nothing_here() {
        let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
        let mut stranger = row(1, "security", "abc", ReviewRequestState::Satisfied);
        stranger.pr_number = 41;
        assert!(reclaim(&[stranger], &tabs).is_empty());
    }

    #[test]
    fn a_tab_in_another_reviews_workspace_does_not_block_this_one() {
        let tabs = vec![
            tab("tab_9", "/repo/.aethyme/reviews/pr-41/security"),
            tab("tab_10", "/repo/.aethyme/reviews/pr-42/code"),
        ];
        assert!(matches!(
            dispatch(&chau7_policy(), &tabs, &[]),
            ReviewDispatchAction::SpawnChau7Review { .. }
        ));
    }

    #[test]
    fn the_slot_count_bounds_concurrent_reviews_of_one_type() {
        let in_flight = vec![
            InFlightReview {
                review_type: "security".into(),
                pull_request: 1,
            },
            InFlightReview {
                review_type: "security".into(),
                pull_request: 2,
            },
        ];
        match dispatch(&chau7_policy(), &[], &in_flight) {
            ReviewDispatchAction::Defer { why, .. } => assert!(why.contains("in flight"), "{why}"),
            other => panic!("expected a defer, got {other:?}"),
        }
    }

    #[test]
    fn another_types_reviews_do_not_consume_this_types_slots() {
        // Separate budgets, so a burst of code reviews cannot silently stop
        // security reviews from happening -- the failure #171 was about.
        let in_flight = vec![
            InFlightReview {
                review_type: "code".into(),
                pull_request: 1,
            },
            InFlightReview {
                review_type: "code".into(),
                pull_request: 2,
            },
            InFlightReview {
                review_type: "code".into(),
                pull_request: 3,
            },
        ];
        assert!(matches!(
            dispatch(&chau7_policy(), &[], &in_flight),
            ReviewDispatchAction::SpawnChau7Review { .. }
        ));
    }

    #[test]
    fn an_occupied_workspace_is_reported_as_such_and_not_as_a_capacity_problem() {
        // Both conditions hold at once. Reporting "no slots" would send an
        // operator looking for capacity they already have.
        let tabs = vec![tab("tab_9", "/repo/.aethyme/reviews/pr-42/security")];
        let in_flight = vec![
            InFlightReview {
                review_type: "security".into(),
                pull_request: 1,
            },
            InFlightReview {
                review_type: "security".into(),
                pull_request: 2,
            },
        ];
        match dispatch(&chau7_policy(), &tabs, &in_flight) {
            ReviewDispatchAction::Defer { why, .. } => {
                assert!(why.contains("occupies"), "{why}");
                assert!(!why.contains("in flight"), "{why}");
            }
            other => panic!("expected a defer, got {other:?}"),
        }
    }

    #[test]
    fn max_concurrent_zero_is_unbounded() {
        let mut policy = chau7_policy();
        policy.default_route.max_concurrent = 0;
        let in_flight: Vec<InFlightReview> = (0..50)
            .map(|n| InFlightReview {
                review_type: "security".into(),
                pull_request: n,
            })
            .collect();
        assert!(matches!(
            dispatch(&policy, &[], &in_flight),
            ReviewDispatchAction::SpawnChau7Review { .. }
        ));
    }

    #[test]
    fn a_review_type_with_a_slash_stays_one_path_segment() {
        // Types are free-form, and a nested directory would no longer match the
        // path the in-flight check looks for.
        let policy = chau7_policy();
        assert_eq!(
            policy.workspace(Path::new("/repo"), 42, "security/authn"),
            "/repo/.aethyme/reviews/pr-42/security-authn"
        );
    }

    #[test]
    fn an_absolute_workspace_root_is_not_joined_to_the_repository() {
        let mut policy = chau7_policy();
        policy.workspace_root = "/var/reviews".into();
        assert_eq!(
            policy.workspace(Path::new("/repo"), 42, "security"),
            "/var/reviews/pr-42/security"
        );
    }

    // -- sandbox (M5) ------------------------------------------------------

    #[test]
    fn a_spawn_carries_a_credential_free_sandbox_outside_the_checkout() {
        let ReviewDispatchAction::SpawnChau7Review {
            workspace, sandbox, ..
        } = dispatch(&chau7_policy(), &[], &[])
        else {
            panic!("expected a spawn");
        };
        assert_eq!(*sandbox, ReviewerSandbox::for_workspace(&workspace));
        assert!(!sandbox.outbox.starts_with(&format!("{workspace}/")));
        assert!(sandbox.gh_config_dir.starts_with(&sandbox.outbox));
        for name in REVIEWER_SCRUBBED_ENV {
            assert!(sandbox.env_remove.iter().any(|removed| removed == name));
            assert!(
                sandbox
                    .command_prefix
                    .windows(2)
                    .any(|pair| pair[0] == "-u" && pair[1] == *name),
                "{name} is not unset by {:?}",
                sandbox.command_prefix
            );
        }
        let set: BTreeMap<&str, &str> = sandbox
            .env_set
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(set["GH_CONFIG_DIR"], sandbox.gh_config_dir);
        assert_eq!(set["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(set["GIT_ASKPASS"], "/usr/bin/false");
        assert_eq!(set["GIT_CONFIG_KEY_0"], "credential.helper");
        assert_eq!(set["GIT_CONFIG_VALUE_0"], "");
    }

    /// The prefix is what the tab actually runs, so run it: with every token
    /// and the agent socket set in the parent, the child must see none of them
    /// and must see `GH_CONFIG_DIR` pointing at the sandbox's empty directory.
    #[cfg(unix)]
    #[test]
    fn the_reviewer_command_prefix_strips_credentials_from_a_real_child() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("pr-7/security");
        let sandbox = ReviewerSandbox::for_workspace(workspace.to_str().unwrap());
        std::fs::create_dir_all(&sandbox.gh_config_dir).unwrap();

        let mut command = std::process::Command::new(&sandbox.command_prefix[0]);
        command.args(&sandbox.command_prefix[1..]).arg("env");
        for name in REVIEWER_SCRUBBED_ENV {
            command.env(name, "secret-value");
        }
        command.env("GIT_ASKPASS", "/usr/local/bin/leaky-helper");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let seen = String::from_utf8(output.stdout).unwrap();
        let vars: BTreeMap<&str, &str> = seen
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();

        for name in REVIEWER_SCRUBBED_ENV {
            assert!(!vars.contains_key(name), "{name} reached the reviewer");
        }
        assert!(!seen.contains("secret-value"), "{seen}");
        assert_eq!(vars["GH_CONFIG_DIR"], sandbox.gh_config_dir);
        assert_eq!(
            std::fs::read_dir(vars["GH_CONFIG_DIR"]).unwrap().count(),
            0,
            "gh must find no stored login"
        );
        assert_eq!(vars["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(vars["GIT_ASKPASS"], "/usr/bin/false");
    }

    #[test]
    fn a_teardown_carries_the_post_the_adapter_makes_for_the_reviewer() {
        let rows = [row(1, "security", "head1", ReviewRequestState::Satisfied)];
        let tabs = [tab("t1", "/repo/.aethyme/reviews/pr-42/security")];
        let teardown = reclaim(&rows, &tabs);
        assert_eq!(teardown.len(), 1);
        let body = "/repo/.aethyme/reviews/pr-42/security.review/review.md";
        assert_eq!(teardown[0].sandbox.body_file, body);
        assert_eq!(
            teardown[0].post_comment_args,
            ["pr", "review", "42", "--comment", "--body-file", body]
        );
        assert_eq!(
            teardown[0].post_request_changes_args[3],
            "--request-changes"
        );
    }

    #[test]
    fn route_instructions_are_appended_and_never_replace_the_generated_prompt() {
        let mut policy = chau7_policy();
        policy.default_route.instructions = Some("Focus on the token cache.".into());
        match dispatch(&policy, &[], &[]) {
            ReviewDispatchAction::SpawnChau7Review { prompt, .. } => {
                assert!(prompt.contains("#42"), "generated part survived");
                assert!(prompt.contains("Focus on the token cache."));
            }
            other => panic!("expected a spawn, got {other:?}"),
        }
    }

    // -- provider comment --------------------------------------------------

    #[test]
    fn a_provider_route_mentions_the_bot_and_names_the_commit() {
        let mut policy = chau7_policy();
        policy.default_route = ReviewRoute {
            backend: ReviewBackend::ProviderComment,
            mention: Some("codex".into()),
            ..ReviewRoute::default()
        };
        match dispatch(&policy, &[], &[]) {
            ReviewDispatchAction::MentionOnPullRequest { ref body, .. } => {
                assert!(body.starts_with("@codex"));
                assert!(body.contains("abc123"));
            }
            other => panic!("expected a mention, got {other:?}"),
        }
        let args = dispatch(&policy, &[], &[]).gh_args().expect("a gh command");
        assert_eq!(
            args[0..3],
            ["pr".to_string(), "comment".to_string(), "42".to_string()]
        );
        assert!(!args.iter().any(|arg| arg == "--repo" || arg == "-R"));
    }

    #[test]
    fn only_the_provider_route_produces_a_gh_command() {
        assert!(dispatch(&chau7_policy(), &[], &[]).gh_args().is_none());
    }

    // -- policy loading ----------------------------------------------------

    fn write_config(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(dir.join(".aethyme/config.toml"), body).unwrap();
    }

    #[test]
    fn a_missing_table_loads_the_disabled_default() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!ReviewRoutingPolicy::load(temp.path()).unwrap().enabled);
    }

    #[test]
    fn a_policy_round_trips_from_toml() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            r#"
[review.routing]
enabled = true

[review.routing.default_route]
backend = "record"

[review.routing.route.security]
backend = "chau7"
max_concurrent = 1

[review.routing.route.code]
backend = "provider_comment"
mention = "codex"
"#,
        );
        let policy = ReviewRoutingPolicy::load(temp.path()).unwrap();
        assert_eq!(policy.route_for("security").backend, ReviewBackend::Chau7);
        assert_eq!(policy.route_for("security").max_concurrent, 1);
        assert_eq!(policy.route_for("code").mention.as_deref(), Some("codex"));
        // Types the repository never mentioned fall back rather than inheriting.
        assert_eq!(
            policy.route_for("performance").backend,
            ReviewBackend::Record
        );
    }

    #[test]
    fn a_provider_route_without_a_mention_is_refused() {
        // It would post a comment nobody is listening for, and look from
        // outside exactly like a review that was requested and never answered.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::MentionRequired { ref review_type, .. }) if review_type == "code"
        ));
    }

    #[test]
    fn a_newer_schema_refuses() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nschema_version = 99\nenabled = true\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::UnsupportedSchema { found: 99, .. })
        ));
    }

    /// The shape an operator writes for #175: routine review goes to the
    /// provider, and a spent budget is the one condition that buys an agent.
    #[test]
    fn a_declared_refusal_edge_parses_and_routes() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\nbackend = \"chau7\"\n",
        );
        let policy = ReviewRoutingPolicy::load(temp.path()).unwrap();

        // The declared backend is untouched for a first attempt.
        assert_eq!(
            policy.route_for("code").backend,
            ReviewBackend::ProviderComment
        );
        assert_eq!(
            policy.effective_route("code", None).backend,
            ReviewBackend::ProviderComment
        );
        // And the edge is taken for the class that declared it.
        assert_eq!(
            policy
                .effective_route("code", Some(RefusalClass::QuotaExhausted))
                .backend,
            ReviewBackend::Chau7
        );
    }

    /// An edge is per class. A rate limit clears itself by waiting, so a
    /// policy that bought an agent only for a spent budget must not spend one
    /// on a refusal that a retry would have fixed for free.
    #[test]
    fn an_undeclared_refusal_class_keeps_the_declared_backend() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\nbackend = \"chau7\"\n",
        );
        let policy = ReviewRoutingPolicy::load(temp.path()).unwrap();
        for class in [
            RefusalClass::RateLimited,
            RefusalClass::ProviderError,
            RefusalClass::Unknown,
        ] {
            assert_eq!(
                policy.effective_route("code", Some(class)).backend,
                ReviewBackend::ProviderComment,
                "{class:?} was not declared and must not reroute"
            );
        }
    }

    /// Declaring nothing must change nothing. This is the whole safety
    /// argument for shipping #175 on by default: an existing repository has no
    /// `on_refusal` table, so no refusal can ever reroute it.
    #[test]
    fn a_policy_with_no_edges_routes_identically_however_it_refused() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n",
        );
        let policy = ReviewRoutingPolicy::load(temp.path()).unwrap();
        for class in [
            RefusalClass::QuotaExhausted,
            RefusalClass::RateLimited,
            RefusalClass::ProviderError,
            RefusalClass::Unknown,
        ] {
            assert_eq!(
                &policy.effective_route("code", Some(class)),
                policy.route_for("code")
            );
        }
    }

    /// Escaping to the backend that just refused is not an escape. Refused at
    /// load, because the failure is otherwise invisible: the operator sees a
    /// configured recovery and gets a second refusal.
    #[test]
    fn a_fallback_to_the_refusing_backend_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\n\
             backend = \"provider_comment\"\nmention = \"codex\"\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::FallbackIsNoOp { .. })
        ));
    }

    /// The same backend with a *different* mention is a real edge: one bot is
    /// spent, another is not. Identity is backend plus mention, not backend.
    #[test]
    fn a_fallback_to_a_different_bot_is_allowed() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\n\
             backend = \"provider_comment\"\nmention = \"claude\"\n",
        );
        let policy = ReviewRoutingPolicy::load(temp.path()).unwrap();
        assert_eq!(
            policy
                .effective_route("code", Some(RefusalClass::QuotaExhausted))
                .mention
                .as_deref(),
            Some("claude")
        );
    }

    /// A mention-less provider fallback posts a comment nobody is listening
    /// for -- the same defect `MentionRequired` already refuses on a route,
    /// which an edge must not be able to sneak past.
    #[test]
    fn a_mention_less_provider_fallback_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"chau7\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\n\
             backend = \"provider_comment\"\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::MentionRequired { .. })
        ));
    }

    /// A fallback has no fallback: `ReviewFallback` has no `on_refusal` field,
    /// and `deny_unknown_fields` turns an attempted chain into a parse error
    /// rather than a silently ignored key.
    #[test]
    fn a_chain_of_fallbacks_cannot_be_configured() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"provider_comment\"\nmention = \"codex\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted]\nbackend = \"chau7\"\n\n\
             [review.routing.route.code.on_refusal.quota_exhausted.on_refusal.quota_exhausted]\n\
             backend = \"record\"\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::Parse { .. })
        ));
    }

    /// End of the chain: the edge must actually change what gets dispatched,
    /// not merely what `effective_route` reports.
    #[test]
    fn a_quota_refusal_dispatches_the_fallback_backend() {
        let policy = ReviewRoutingPolicy {
            enabled: true,
            default_route: ReviewRoute {
                backend: ReviewBackend::ProviderComment,
                mention: Some("codex".into()),
                on_refusal: BTreeMap::from([(
                    RefusalClass::QuotaExhausted,
                    ReviewFallback {
                        backend: ReviewBackend::Chau7,
                        mention: None,
                        instructions: None,
                        max_concurrent: 1,
                        stale_after_minutes: 60,
                    },
                )]),
                ..ReviewRoute::default()
            },
            ..Default::default()
        };

        assert!(matches!(
            dispatch(&policy, &[], &[]),
            ReviewDispatchAction::MentionOnPullRequest { .. }
        ));
        assert!(matches!(
            dispatch_after(&policy, &[], &[], Some(RefusalClass::QuotaExhausted)),
            ReviewDispatchAction::SpawnChau7Review { .. }
        ));
    }

    /// The fallback's own slot count governs once the edge is taken. A route
    /// that allows two cheap provider mentions must not thereby allow two
    /// concurrent agents on the operator's machine.
    #[test]
    fn the_fallback_bounds_concurrency_with_its_own_slot_count() {
        let policy = ReviewRoutingPolicy {
            enabled: true,
            default_route: ReviewRoute {
                backend: ReviewBackend::ProviderComment,
                mention: Some("codex".into()),
                max_concurrent: 8,
                on_refusal: BTreeMap::from([(
                    RefusalClass::QuotaExhausted,
                    ReviewFallback {
                        backend: ReviewBackend::Chau7,
                        mention: None,
                        instructions: None,
                        max_concurrent: 1,
                        stale_after_minutes: 60,
                    },
                )]),
                ..ReviewRoute::default()
            },
            ..Default::default()
        };
        let running = [InFlightReview {
            review_type: "security".into(),
            pull_request: 41,
        }];
        assert!(matches!(
            dispatch_after(&policy, &[], &running, Some(RefusalClass::QuotaExhausted)),
            ReviewDispatchAction::Defer { .. }
        ));
    }

    #[test]
    fn an_unknown_backend_is_refused_rather_than_defaulted() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.routing]\nenabled = true\n\n\
             [review.routing.route.code]\nbackend = \"chau8\"\n",
        );
        assert!(matches!(
            ReviewRoutingPolicy::load(temp.path()),
            Err(ReviewRoutingError::Parse { .. })
        ));
    }
}
