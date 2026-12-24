//! Making Aethyme's review record visible on the pull request itself.
//!
//! A reviewer looking at a pull request should not have to ask Aethyme what
//! Aethyme thinks. The record already exists; this module turns it into the two
//! things GitHub renders natively -- one comment and some labels -- so the
//! information arrives where the decision is being made.
//!
//! Two rules keep that from becoming vandalism of someone else's pull request.
//!
//! **The broker may project what it records; it may not write what it does not
//! own.** A *recomputable* fact can be written, deleted, and rederived with no
//! loss: `area:backend` comes from a trailer that is still in the commit. A
//! *decision* has no source to re-derive from -- once written it **is** the
//! source, and a broker that rewrites it destroys the only copy. So a label a
//! human sets to mean something is [`PrProjectionPolicy::reserved`]: read,
//! never written, never removed.
//!
//! **One owned comment, edited in place.** Identified by [`COMMENT_MARKER`], an
//! HTML comment GitHub renders as nothing. Idempotent by construction: the body
//! is a pure function of the record, so a crash between deciding and writing
//! costs at most a repeated edit to identical content, which GitHub treats as a
//! no-op. Appending instead would make every crash permanently visible.
//!
//! Like [`crate::review_trigger`], nothing here performs an action. The output
//! is a list of [`PrProjectionAction`] values carrying the `gh` arguments a
//! caller passes to `broker gh`; the judgement is testable without a network.

use crate::quality_report::QualityReport;
use crate::review_trigger::{ClassificationConflict, CommitClassification, ReviewType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

mod actions;
mod comment;
mod comment_lookup;
mod defaults;
mod labels;
mod owned;
mod policy;
mod project;
mod state;

pub use comment::render_comment;
pub use comment_lookup::find_owned_comment;
pub use comment_lookup::rest_comment_id;
pub(crate) use defaults::default_label_prefix;
use defaults::default_projection_schema_version;
use defaults::default_true;
use labels::desired_labels;
use labels::label_color;
use labels::label_description;
pub use project::project;

/// Current shape of the `[review.projection]` table.
pub const PR_PROJECTION_SCHEMA_VERSION: u32 = 1;

/// Marks the one comment on a pull request that Aethyme owns.
///
/// Rendered as nothing by GitHub, and stable across versions: changing it would
/// orphan every comment already written and start a second one beside it.
pub const COMMENT_MARKER: &str = "<!-- aethyme:review -->";

// ---------------------------------------------------------------------------
// What Aethyme has to say
// ---------------------------------------------------------------------------

/// Where one review dimension currently stands.
///
/// Deliberately excludes any verdict. Whether a change is *good* is the
/// reviewer's to say and is recorded by the provider; what Aethyme knows is
/// whether it asked, and what came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedReviewState {
    /// Requested, no answer yet.
    Requested,
    /// A reviewer is working on it.
    Running,
    /// Evidence arrived that satisfies the policy.
    Satisfied,
    /// Eligible, held back by the schedule. Will be reconsidered.
    Deferred,
    /// Eligible, deliberately not happening for this change.
    Skipped,
    /// Asked for, and the attempt failed. Distinct from `Skipped` because
    /// nobody chose this one, and a reader needs to tell those apart.
    Failed,
    /// A person excused this dimension for this head, on the record.
    ///
    /// Never rendered as `Satisfied`, however convenient that would be for
    /// whoever wants the pull request green. The comment is where a reviewer
    /// looks to see what Aethyme actually did, and a waiver shown as a tick
    /// would make the comment assert a review that never ran (#172).
    Waived,
}

/// One dimension's standing, as Aethyme recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedReview {
    pub review_type: ReviewType,
    pub state: ProjectedReviewState,
    /// Why this state, in the record's own words -- a rule name, a debounce
    /// window, a provider error.
    #[serde(default)]
    pub detail: Option<String>,
}

/// Everything to be projected onto one pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewProjection {
    /// Head commit these reviews are bound to. Shown so a reader can see at a
    /// glance whether the summary is about the code currently on the branch.
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub reviews: Vec<ProjectedReview>,
    #[serde(default)]
    pub classification: CommitClassification,
    #[serde(default)]
    pub conflicts: Vec<ClassificationConflict>,
    /// Optional advisory evidence rendered inside this same owned comment.
    /// The quality report never creates a second provider comment.
    #[serde(default)]
    pub quality_report: Option<QualityReport>,
    /// Size and risk measured from the diff (#584). When present, the risk
    /// label shows its effective risk -- computed, raised by a declaration,
    /// never lowered by one -- and a size label is added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<crate::ChangeClassification>,
    /// Labels review rules asked for (#584), written under `label_prefix`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_labels: Vec<String>,
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// The `[review.projection]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrProjectionPolicy {
    #[serde(default = "default_projection_schema_version")]
    pub schema_version: u32,
    /// Default off. A repository that has not asked for this gets a pull
    /// request byte-for-byte identical to one from a broker without it.
    #[serde(default)]
    pub enabled: bool,
    /// Maintain the owned summary comment.
    #[serde(default = "default_true")]
    pub comment: bool,
    /// Namespace every label the broker writes.
    ///
    /// This prefix is the entire safety mechanism for labels: a label outside it
    /// is somebody else's and is never touched, so the broker cannot get into a
    /// flap with CI or with a human over the same name.
    #[serde(default = "default_label_prefix")]
    pub label_prefix: String,
    /// Label declared areas (`aethyme/area:backend`).
    #[serde(default = "default_true")]
    pub label_areas: bool,
    /// Label declared surfaces (`aethyme/surface:auth`).
    #[serde(default = "default_true")]
    pub label_surfaces: bool,
    /// Label risk (`aethyme/risk:high`): the measured risk raised by any
    /// declaration, or the declared risk alone when nothing was measured.
    #[serde(default = "default_true")]
    pub label_risk: bool,
    /// Label the measured size tier (`aethyme/size:large`, #584).
    #[serde(default = "default_true")]
    pub label_size: bool,
    /// Label review dimensions still owed an answer (`aethyme/review:security`).
    #[serde(default = "default_true")]
    pub label_reviews: bool,
    /// Label suffixes under `label_prefix` that the broker reads and never
    /// writes or removes.
    ///
    /// This is where a human parks a decision inside the broker's namespace --
    /// `aethyme/skip-review` on a pull request that has been judged by hand.
    /// Without this list, reconciliation would see an unrecognised label under
    /// its own prefix and helpfully delete the only record of that judgement.
    #[serde(default)]
    pub reserved: BTreeSet<String>,
    /// Suffixes of labels the broker must never remove but that are not a
    /// human's skip-review decision: the `[review.boundaries]` exemption
    /// labels. Kept apart from [`Self::reserved`] so an exemption label does
    /// not also suppress rule comments and other controls that read it. Only
    /// [`Self::owns`] reads this set; it is not configurable here.
    #[serde(skip)]
    pub protected_labels: BTreeSet<String>,
    /// Create a label that does not exist in the repository yet.
    ///
    /// On by default because `gh pr edit --add-label` fails outright on an
    /// unknown label, so off means an operator must pre-create every label the
    /// classification vocabulary can produce.
    #[serde(default = "default_true")]
    pub create_missing_labels: bool,
}

/// Why a projection policy could not be used.
#[derive(Debug, thiserror::Error)]
pub enum PrProjectionError {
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
        "{path}: review.projection schema_version {found} is newer than this broker understands \
         ({supported}); upgrade aethyme or pin the policy"
    )]
    UnsupportedSchema {
        path: String,
        found: u32,
        supported: u32,
    },
    #[error("{path}: review.projection label_prefix must not be empty")]
    EmptyLabelPrefix { path: String },
}

// ---------------------------------------------------------------------------
// What GitHub currently shows
// ---------------------------------------------------------------------------

/// The comment on a pull request that carries [`COMMENT_MARKER`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedComment {
    pub id: i64,
    pub body: String,
}

/// Observed pull request state, supplied by the caller from `gh`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrProjectionFacts {
    pub pull_request: i64,
    /// Labels currently on the pull request.
    pub current_labels: Vec<String>,
    /// Labels that exist in the repository at all. A desired label absent here
    /// has to be created before it can be applied.
    pub repository_labels: BTreeSet<String>,
    pub owned_comment: Option<OwnedComment>,
    /// The broker's own review rule comments (#596), by key. `None` when the
    /// comments, or the identity `gh` acts as, could not be read: a rule
    /// comment then writes nothing rather than risk a duplicate or an edit to
    /// somebody else's comment.
    pub rule_comments: Option<std::collections::BTreeMap<String, OwnedComment>>,
}

// ---------------------------------------------------------------------------
// Decisions
// ---------------------------------------------------------------------------

/// One mutation to make on a pull request.
///
/// A value, not an effect. [`Self::gh_args`] renders the arguments to pass
/// after `--` to `aethyme broker advanced gh`, which is the only path allowed to perform
/// them; [`Self::reason`] renders that command's required authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PrProjectionAction {
    /// No owned comment exists yet.
    CreateComment {
        body: String,
    },
    /// One exists and its content has drifted from the record.
    UpdateComment {
        comment_id: i64,
        body: String,
    },
    /// A desired label the repository has never heard of.
    CreateLabel {
        name: String,
        color: String,
        description: String,
    },
    AddLabels {
        names: Vec<String>,
    },
    /// Ours, under our prefix, no longer derivable from the record.
    RemoveLabels {
        names: Vec<String>,
    },
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

impl From<aethyme_config::ConfigSourceError> for PrProjectionError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> PrProjectionPolicy {
        PrProjectionPolicy {
            enabled: true,
            ..Default::default()
        }
    }

    fn review(review_type: &str, state: ProjectedReviewState) -> ProjectedReview {
        ProjectedReview {
            review_type: review_type.to_string(),
            state,
            detail: None,
        }
    }

    fn projection() -> ReviewProjection {
        ReviewProjection {
            head: Some("abc1234".to_string()),
            reviews: vec![review("security", ProjectedReviewState::Requested)],
            classification: crate::review_trigger::parse_classification(
                "feat: x\n\nArea: backend\nSurface: auth\nRisk: high\n",
            ),
            conflicts: Vec::new(),
            quality_report: None,
            change: None,
            rule_labels: Vec::new(),
        }
    }

    fn facts() -> PrProjectionFacts {
        PrProjectionFacts {
            pull_request: 42,
            ..Default::default()
        }
    }

    fn names(action: &PrProjectionAction) -> Vec<String> {
        match action {
            PrProjectionAction::AddLabels { names }
            | PrProjectionAction::RemoveLabels { names } => names.clone(),
            other => panic!("not a label action: {other:?}"),
        }
    }

    // -- opt-in ------------------------------------------------------------

    #[test]
    fn a_disabled_policy_touches_nothing() {
        let mut off = policy();
        off.enabled = false;
        assert!(project(&off, &projection(), &facts()).is_empty());
    }

    // -- the owned comment -------------------------------------------------

    #[test]
    fn a_first_run_creates_the_comment_and_a_second_run_changes_nothing() {
        let policy = policy();
        let record = projection();
        let actions = project(&policy, &record, &facts());
        let body = match &actions[0] {
            PrProjectionAction::CreateComment { body } => body.clone(),
            other => panic!("expected CreateComment, got {other:?}"),
        };

        // Feed the created comment back as observed state. The steady state has
        // to cost zero writes, or every scheduler tick posts an "edited" event
        // to everyone subscribed to the pull request.
        let mut settled = facts();
        settled.owned_comment = Some(OwnedComment { id: 7, body });
        settled.current_labels = vec![
            "aethyme/area:backend".into(),
            "aethyme/surface:auth".into(),
            "aethyme/risk:high".into(),
            "aethyme/review:security".into(),
        ];
        settled.repository_labels = settled.current_labels.iter().cloned().collect();
        assert!(
            project(&policy, &record, &settled).is_empty(),
            "{:?}",
            project(&policy, &record, &settled)
        );
    }

    #[test]
    fn a_changed_record_edits_the_existing_comment_rather_than_adding_one() {
        let mut stale = facts();
        stale.owned_comment = Some(OwnedComment {
            id: 7,
            body: format!("{COMMENT_MARKER}\nold\n"),
        });
        let actions = project(&policy(), &projection(), &stale);
        assert!(matches!(
            actions[0],
            PrProjectionAction::UpdateComment { comment_id: 7, .. }
        ));
    }

    #[test]
    fn a_review_refresh_preserves_the_quality_section_in_the_same_comment() {
        let quality = format!(
            "{}\nold quality\n{}\n",
            crate::QUALITY_REPORT_SECTION_MARKER,
            crate::QUALITY_REPORT_SECTION_END_MARKER
        );
        let mut observed = facts();
        observed.owned_comment = Some(OwnedComment {
            id: 7,
            body: format!("{COMMENT_MARKER}\nold review\n\n{quality}"),
        });
        let actions = project(&policy(), &projection(), &observed);
        let PrProjectionAction::UpdateComment { body, .. } = &actions[0] else {
            panic!("the review projection should update its owned comment");
        };
        assert!(body.contains("old quality"));
        assert_eq!(body.matches(COMMENT_MARKER).count(), 1);
        assert_eq!(
            body.matches(crate::QUALITY_REPORT_SECTION_MARKER).count(),
            1
        );
    }

    #[test]
    fn the_owned_comment_is_found_by_its_marker_and_the_first_wins() {
        let found = find_owned_comment([
            (1, "unrelated review comment"),
            (2, &format!("{COMMENT_MARKER}\nfirst")),
            (3, &format!("{COMMENT_MARKER}\nduplicate")),
        ]);
        // A duplicate is possible after a crash; editing the older one
        // consistently beats alternating between the two.
        assert_eq!(found.unwrap().id, 2);
        assert!(find_owned_comment([(1, "nothing of ours")]).is_none());
    }

    #[test]
    fn the_rest_comment_id_comes_from_the_url_not_the_node_id() {
        // A real payload from `gh pr view --json comments`. The node id is the
        // only thing in it that looks like an identifier, and it is the wrong
        // one -- reading it as a number is how a repository ends up with one
        // Aethyme comment per sweep.
        assert_eq!(
            rest_comment_id("https://github.com/schiste/Aethyme/pull/179#issuecomment-5644766269"),
            Some(5_644_766_269)
        );
        assert_eq!(rest_comment_id("IC_kwDOQ07FcM8AAAABUHRMPQ"), None);
        // A review comment carries a different fragment and a different REST
        // collection; borrowing its id would edit an unrelated comment.
        assert_eq!(
            rest_comment_id("https://github.com/o/r/pull/1#discussion_r123"),
            None
        );
        assert_eq!(rest_comment_id("https://github.com/o/r/pull/1"), None);
    }

    #[test]
    fn the_rendered_body_is_stable_across_renders() {
        // Sorting is load-bearing: the no-op case above is only true because
        // the same record always renders byte-identically.
        assert_eq!(render_comment(&projection()), render_comment(&projection()));
        assert!(render_comment(&projection()).starts_with(COMMENT_MARKER));
    }

    #[test]
    fn a_mismatch_is_shown_together_with_the_fact_that_it_waived_nothing() {
        let mut record = projection();
        record.conflicts = vec![ClassificationConflict {
            declared_area: "frontend".to_string(),
            contradicted_by: vec!["crates/aethyme-broker/src/lib.rs".to_string()],
        }];
        let body = render_comment(&record);
        assert!(body.contains("frontend"));
        assert!(body.contains("never removes one"), "{body}");
    }

    // -- labels ------------------------------------------------------------

    #[test]
    fn labels_are_derived_from_the_record_and_namespaced() {
        let mut known = facts();
        known.repository_labels = [
            "aethyme/area:backend",
            "aethyme/surface:auth",
            "aethyme/risk:high",
            "aethyme/review:security",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let actions = project(&policy(), &projection(), &known);
        let add = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::AddLabels { .. }))
            .expect("labels to add");
        assert_eq!(
            names(add),
            vec![
                "aethyme/area:backend",
                "aethyme/review:security",
                "aethyme/risk:high",
                "aethyme/surface:auth",
            ]
        );
    }

    #[test]
    fn a_foreign_label_is_never_removed() {
        let mut record = projection();
        record.classification = CommitClassification::default();
        record.reviews.clear();

        let mut current = facts();
        current.current_labels = vec![
            "bug".into(),
            "needs-triage".into(),
            "codex-review".into(),
            "aethyme/area:backend".into(),
        ];
        let actions = project(&policy(), &record, &current);
        let remove = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::RemoveLabels { .. }))
            .expect("a stale label of ours");
        // Only ours. A broker that removed `codex-review` would be in a flap
        // with whatever put it there by the next tick.
        assert_eq!(names(remove), vec!["aethyme/area:backend"]);
    }

    #[test]
    fn a_reserved_label_is_read_but_never_removed() {
        // The recomputable/decided line. `aethyme/skip-review` is a human
        // judgement with no source to re-derive it from, so the broker removing
        // it would destroy the only copy.
        let mut with_reserved = policy();
        with_reserved.reserved.insert("skip-review".to_string());

        let mut record = projection();
        record.classification = CommitClassification::default();
        record.reviews.clear();

        let mut current = facts();
        current.current_labels = vec!["aethyme/skip-review".into(), "aethyme/area:backend".into()];
        let actions = project(&with_reserved, &record, &current);
        let remove = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::RemoveLabels { .. }))
            .expect("a stale label of ours");
        assert_eq!(names(remove), vec!["aethyme/area:backend"]);
    }

    #[test]
    fn an_exempt_label_is_never_removed_and_does_not_join_the_reserved_set() {
        let boundaries: toml::Value = toml::from_str(
            "groups = { a = [\"a/**\"] }\nexempt_labels = [\"aethyme/boundary-exempt\"]",
        )
        .unwrap();
        let boundaries = crate::BoundaryPolicy::from_value(&boundaries).unwrap();
        let mut with_exempt = policy();
        with_exempt.reserve_boundary_exemptions(Some(&boundaries));
        assert!(
            with_exempt.reserved.is_empty(),
            "{:?}",
            with_exempt.reserved
        );

        let mut record = projection();
        record.classification = CommitClassification::default();
        record.reviews.clear();
        let mut current = facts();
        current.current_labels = vec![
            "aethyme/boundary-exempt".into(),
            "aethyme/area:backend".into(),
        ];
        let actions = project(&with_exempt, &record, &current);
        let remove = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::RemoveLabels { .. }))
            .expect("a stale label of ours");
        assert_eq!(names(remove), vec!["aethyme/area:backend"]);
    }

    #[test]
    fn a_label_the_repository_lacks_is_created_first() {
        let actions = project(&policy(), &projection(), &facts());
        let created: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                PrProjectionAction::CreateLabel { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(created.len(), 4, "{actions:?}");
        // Creation must precede the edit that applies them.
        let create_at = actions
            .iter()
            .position(|a| matches!(a, PrProjectionAction::CreateLabel { .. }))
            .unwrap();
        let add_at = actions
            .iter()
            .position(|a| matches!(a, PrProjectionAction::AddLabels { .. }))
            .unwrap();
        assert!(create_at < add_at);
    }

    #[test]
    fn without_creation_an_unknown_label_is_dropped_rather_than_failing_the_set() {
        // `gh pr edit --add-label` rejects the whole call on one unknown label,
        // so including it would lose the applicable ones too.
        let mut no_create = policy();
        no_create.create_missing_labels = false;
        let mut known = facts();
        known.repository_labels = ["aethyme/risk:high"]
            .into_iter()
            .map(String::from)
            .collect();
        let actions = project(&no_create, &projection(), &known);
        let add = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::AddLabels { .. }))
            .expect("the one known label");
        assert_eq!(names(add), vec!["aethyme/risk:high"]);
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, PrProjectionAction::CreateLabel { .. }))
        );
    }

    #[test]
    fn a_satisfied_review_drops_its_outstanding_label() {
        let mut record = projection();
        record.reviews = vec![review("security", ProjectedReviewState::Satisfied)];
        let mut current = facts();
        current.current_labels = vec!["aethyme/review:security".into()];
        let actions = project(&policy(), &record, &current);
        let remove = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::RemoveLabels { .. }))
            .expect("the outstanding marker to go");
        assert_eq!(names(remove), vec!["aethyme/review:security"]);
    }

    /// A waiver settles the dimension, so the outstanding marker goes -- that
    /// is the point of waiving. What must not go with it is the distinction
    /// from a review that happened.
    #[test]
    fn a_waived_review_drops_its_outstanding_label_without_claiming_a_review() {
        let mut record = projection();
        record.reviews = vec![ProjectedReview {
            review_type: "security".to_string(),
            state: ProjectedReviewState::Waived,
            detail: Some("Ada <ada@example.com>: reviewed offline".to_string()),
        }];
        let mut current = facts();
        current.current_labels = vec!["aethyme/review:security".into()];
        let actions = project(&policy(), &record, &current);
        let remove = actions
            .iter()
            .find(|a| matches!(a, PrProjectionAction::RemoveLabels { .. }))
            .expect("the outstanding marker to go");
        assert_eq!(names(remove), vec!["aethyme/review:security"]);

        let comment = render_comment(&record);
        assert!(
            comment.contains("waived"),
            "the comment has to say it was waived: {comment}"
        );
        assert!(
            comment.contains("Ada <ada@example.com>: reviewed offline"),
            "and by whom, and why: {comment}"
        );
        assert!(
            !comment.contains("satisfied"),
            "a waiver rendered as a completed review is the confusion #172 is \
             about: {comment}"
        );
    }

    /// Every state needs its own glyph and word. Two states sharing either one
    /// would make the comment lie about one of them.
    #[test]
    fn no_two_projected_states_read_alike() {
        let states = [
            ProjectedReviewState::Requested,
            ProjectedReviewState::Running,
            ProjectedReviewState::Satisfied,
            ProjectedReviewState::Deferred,
            ProjectedReviewState::Skipped,
            ProjectedReviewState::Failed,
            ProjectedReviewState::Waived,
        ];
        let words: BTreeSet<&str> = states.iter().map(|state| state.as_str()).collect();
        let icons: BTreeSet<&str> = states.iter().map(|state| state.icon()).collect();
        assert_eq!(words.len(), states.len(), "{words:?}");
        assert_eq!(icons.len(), states.len(), "{icons:?}");
    }

    // -- transport ---------------------------------------------------------

    #[test]
    fn gh_arguments_never_name_the_repository() {
        // `broker gh --repo owner/name` asserts it once and refuses a second
        // target inside the arguments; `gh api` uses placeholders it resolves.
        let actions = [
            PrProjectionAction::CreateComment { body: "b".into() },
            PrProjectionAction::UpdateComment {
                comment_id: 9,
                body: "b".into(),
            },
            PrProjectionAction::AddLabels {
                names: vec!["aethyme/area:backend".into()],
            },
            PrProjectionAction::RemoveLabels {
                names: vec!["aethyme/area:backend".into()],
            },
            PrProjectionAction::CreateLabel {
                name: "aethyme/area:backend".into(),
                color: "0e8a16".into(),
                description: "d".into(),
            },
        ];
        for action in &actions {
            let args = action.gh_args(42, "acme/product");
            assert!(
                !args.iter().any(|arg| arg == "--repo" || arg == "-R"),
                "{action:?} names a repository: {args:?}"
            );
            assert!(!action.reason(42).is_empty());
        }
        assert_eq!(
            actions[1].gh_args(42, "acme/product")[1..4],
            ["-X", "PATCH", "repos/acme/product/issues/comments/9"]
        );
    }

    /// Every write the projection and the quality report emit has to pass the
    /// #566 ref guard and the target resolver exactly as the coordinated lane
    /// runs them, with no acknowledgement. `{owner}/{repo}` placeholders or
    /// `--method` made the comment update unverifiable, so `review run` could
    /// create the Aethyme comment once and never edit it again.
    #[test]
    fn every_projection_write_passes_the_ref_guard_without_acknowledgement() {
        use crate::gh_ref_guard::{Verdict, assess};
        let repository = "Acme/Product";
        let projection = [
            PrProjectionAction::CreateComment { body: "b".into() },
            PrProjectionAction::UpdateComment {
                comment_id: 9,
                body: "b".into(),
            },
            PrProjectionAction::CreateLabel {
                name: "aethyme/size:large".into(),
                color: "0e8a16".into(),
                description: "d".into(),
            },
            PrProjectionAction::AddLabels {
                names: vec!["aethyme/size:large".into()],
            },
            PrProjectionAction::RemoveLabels {
                names: vec!["aethyme/size:trivial".into()],
            },
        ];
        let quality = [
            crate::QualityReportPublicationAction::CreateComment { body: "b".into() },
            crate::QualityReportPublicationAction::UpdateComment {
                comment_id: 9,
                body: "b".into(),
            },
        ];
        let calls = projection
            .iter()
            .map(|action| action.gh_args(42, repository))
            .chain(quality.iter().map(|action| action.gh_args(42, repository)));
        for args in calls {
            crate::resolve_github_target(repository, &args)
                .unwrap_or_else(|error| panic!("{args:?} names another target: {error}"));
            let verdict = assess(&args, repository);
            assert!(
                matches!(verdict, Verdict::NoRefWrite | Verdict::SafeWrite),
                "{args:?} needs an acknowledgement: {verdict:?}"
            );
        }
    }

    #[test]
    fn a_label_set_is_one_call_not_one_call_per_label() {
        // Each call takes the repository write lock; six labels must not queue
        // six times.
        let action = PrProjectionAction::AddLabels {
            names: vec!["aethyme/area:backend".into(), "aethyme/surface:auth".into()],
        };
        let args = action.gh_args(42, "acme/product");
        assert_eq!(
            args,
            vec![
                "pr",
                "edit",
                "42",
                "--add-label",
                "aethyme/area:backend,aethyme/surface:auth"
            ]
        );
    }

    // -- policy loading ----------------------------------------------------

    fn write_config(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(dir.join(".aethyme/config.toml"), body).unwrap();
    }

    #[test]
    fn a_missing_table_loads_the_disabled_default() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!PrProjectionPolicy::load(temp.path()).unwrap().enabled);
        write_config(temp.path(), "[review]\nenabled = true\n");
        assert!(!PrProjectionPolicy::load(temp.path()).unwrap().enabled);
    }

    #[test]
    fn a_policy_round_trips_from_toml() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.projection]\nenabled = true\nlabel_prefix = \"review/\"\n\
             label_risk = false\nreserved = [\"skip-review\"]\n",
        );
        let policy = PrProjectionPolicy::load(temp.path()).unwrap();
        assert!(policy.enabled && !policy.label_risk && policy.comment);
        assert_eq!(policy.label("area", "backend"), "review/area:backend");
        assert!(policy.reserved.contains("skip-review"));
    }

    #[test]
    fn an_empty_label_prefix_is_refused() {
        // Every label in the repository would look like ours, and reconciliation
        // would remove all of them.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.projection]\nenabled = true\nlabel_prefix = \"\"\n",
        );
        assert!(matches!(
            PrProjectionPolicy::load(temp.path()),
            Err(PrProjectionError::EmptyLabelPrefix { .. })
        ));
    }

    #[test]
    fn a_newer_schema_refuses() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.projection]\nschema_version = 99\nenabled = true\n",
        );
        assert!(matches!(
            PrProjectionPolicy::load(temp.path()),
            Err(PrProjectionError::UnsupportedSchema { found: 99, .. })
        ));
    }
}
