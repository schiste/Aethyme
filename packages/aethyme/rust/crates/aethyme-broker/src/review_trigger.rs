//! Deciding which reviews a change needs, and whether to spend one now.
//!
//! Two questions that look like one and are not. *Eligibility* is a property of
//! the change: does this diff touch something that wants a security review.
//! *Scheduling* is a property of the moment: a pull request under active
//! development raises the same eligibility on every push, and a provider whose
//! review quota is finite cannot answer all of them. Fusing the two is what
//! always-on review already does badly -- it fires every type on every trigger
//! until the quota is gone, and then the dimension that stopped producing
//! evidence is the one nobody chose to sacrifice.
//!
//! So the policy is evaluated in two passes. [`eligible_types`] answers the
//! first question from facts alone and is a pure function of the change.
//! [`schedule`] answers the second from what has already been spent, and is the
//! only place a decision depends on history.
//!
//! Nothing here performs a review or talks to a provider. The output is a
//! [`ReviewTriggerDecision`] -- a value an adapter executes and a test can
//! assert on without a network.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod actions;
mod classification;
mod combine;
mod conflicts;
mod decide;
mod defaults;
mod eligibility;
mod matching;
mod policy_check;
mod policy_load;
mod rule_match;
mod rule_terms;

pub use actions::rule_actions;
pub use classification::parse_classification;
pub(crate) use classification::risk_rank;
pub use conflicts::classification_conflicts;
pub use decide::decide;
pub use decide::schedule;
use defaults::default_trigger_schema_version;
pub use eligibility::eligible_types;
pub(crate) use policy_check::path_matches;
pub(crate) use rule_match::RuleMatch;

/// Current shape of the `[review.trigger]` table.
///
/// Separate from `REVIEW_POLICY_SCHEMA_VERSION` on purpose: the lifecycle
/// policy and the trigger policy are versioned independently so adding a
/// predicate does not force a migration on repositories that only use the
/// lifecycle.
pub const REVIEW_TRIGGER_SCHEMA_VERSION: u32 = 1;

/// A review dimension. Free-form because the set is repository policy, not a
/// property of the broker: a repository that wants `performance` alongside
/// `code` and `security` declares one, and every rule keys off the same string.
pub type ReviewType = String;

// ---------------------------------------------------------------------------
// What the author told us
// ---------------------------------------------------------------------------

/// Classification the author declared, read from commit-message trailers.
///
/// The agent that wrote the change already knows whether it touched
/// authentication. Asking it later costs a whole turn and re-derives, less
/// accurately, what was known at the time; a trailer on a commit message the
/// agent is already composing costs nothing. So this is captured at the source
/// and is why [`ChangeFacts`] carries it rather than inferring it.
///
/// **A declaration may escalate a review, never waive one.** Every field here
/// is author-supplied and therefore unverified -- it can be mistaken, stale, or
/// in a hostile case chosen to dodge a dimension. [`eligible_types`] unions
/// declarations with the path-derived floor rather than intersecting, so a
/// wrong declaration costs an unnecessary review and can never remove a
/// required one. That is what makes trusting an unverified signal safe.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitClassification {
    /// `Area:` -- broad part of the system, e.g. `backend`, `frontend`.
    #[serde(default)]
    pub areas: BTreeSet<String>,
    /// `Surface:` -- named sensitive surfaces, e.g. `auth`, `storage`.
    #[serde(default)]
    pub surfaces: BTreeSet<String>,
    /// `Risk:` -- the author's own severity call.
    #[serde(default)]
    pub risk: Option<String>,
    /// `Review:` -- a dimension the author explicitly asked for.
    #[serde(default)]
    pub requested: BTreeSet<String>,
    /// `Model:` -- the model that wrote the change.
    ///
    /// Declared rather than inferred. A `Co-Authored-By` line is not a
    /// reliable substitute: it is written by convention, carries a human-facing
    /// name rather than a stable identifier, and appears on commits a model only
    /// helped with. A rule that refuses to let a model review its own output
    /// must not fire on a guess, so this is populated only when an author says
    /// so outright.
    #[serde(default)]
    pub model: Option<String>,
    /// `Boundary-Exempt:` -- the reason a change may cross a
    /// `[review.boundaries]` boundary. The first reason wins; an empty reason
    /// declares nothing. Never part of [`Self::is_empty`]: it is not a claim
    /// about the diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_exempt: Option<String>,
}

/// Trailer keys this understands, lowercased.
const TRAILER_AREA: &str = "area";

const TRAILER_SURFACE: &str = "surface";

const TRAILER_RISK: &str = "risk";

const TRAILER_REVIEW: &str = "review";

const TRAILER_MODEL: &str = "model";

// ---------------------------------------------------------------------------
// What actually happened
// ---------------------------------------------------------------------------

/// A lifecycle transition a rule can fire on.
///
/// `ReplacementCommit` and `AdditionalCommit` are separate because collapsing
/// them into "the head moved" is half of why always-on review over-fires: a
/// force-push that rewrites the same logical change and a commit stacked on top
/// of reviewed work justify different responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewTrigger {
    PullRequestOpened,
    ReadyForReview,
    Reopened,
    /// The head was rewritten -- force-push, amend, rebase.
    ReplacementCommit,
    /// A new commit was added on top of the existing head.
    AdditionalCommit,
    BaseRetargeted,
    ReviewDismissed,
    MergeQueueEntered,
    /// A periodic sweep, for rules that exist to catch what events missed.
    Scheduled,
    /// `broker review request`, which bypasses eligibility entirely.
    Manual,
    /// A provider completed a review that Aethyme did not request.
    ///
    /// This is a ledger fact, not a policy trigger. It is deliberately part
    /// of the shared vocabulary so an unsolicited completion can be recorded
    /// without inventing a request or a backend-specific state.
    Unsolicited,
}

/// Everything a predicate may read about one change.
///
/// Gathered by the caller from git and the provider, never fetched here, so the
/// whole decision is testable without a repository or a network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeFacts {
    pub trigger: Option<ReviewTrigger>,
    /// Repository-relative paths touched by the change, a rename's source and
    /// destination both.
    pub paths: Vec<String>,
    /// Whether `paths` is every path the change touches. `false` (the default)
    /// means a path rule that matched none of them may still apply.
    pub paths_complete: bool,
    /// What the author declared, merged across the change's commits.
    pub classification: CommitClassification,
    /// A pull request from a fork, which is the classic untrusted-input case.
    /// `None` when that was not read, which is never "ours".
    pub from_fork: Option<bool>,
    /// The author has not previously landed a change here. `None` when that
    /// was not read, which is never "established".
    pub first_time_contributor: Option<bool>,
    /// Model that authored the change, when Aethyme recorded one.
    ///
    /// Carried so a rule can require a reviewer that is not the author: a
    /// reviewer running the model that wrote the code has correlated blind
    /// spots exactly where review is supposed to be independent.
    pub authored_by_model: Option<String>,
    /// Size and risk measured from the diff (#584). `None` when the change
    /// was not measured; a rule conditioned on it then never matches.
    pub change: Option<crate::ChangeClassification>,
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// One `[[review.trigger.rule]]` entry: when this matches, require these types.
///
/// Every field is a condition, and an absent field is not a condition. A rule
/// with no conditions at all matches every change, which is a legitimate way to
/// say "always code-review" and is why there is no guard against it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewTriggerRule {
    /// Human-readable, used in the decision's reason so an operator can tell
    /// which rule spent their quota.
    #[serde(default)]
    pub name: Option<String>,
    /// Review types this rule requires when it matches.
    #[serde(default)]
    pub require: Vec<ReviewType>,
    /// Review types this rule waives when it matches (#584): a waiver bound to
    /// the head, with a generated reason. Never for a change carrying a
    /// guarded signal, never over a type another rule requires, and only for
    /// the types named here -- there is no wildcard.
    #[serde(default)]
    pub waive: Vec<ReviewType>,
    /// Labels this rule adds under the projection's `label_prefix` when it
    /// matches (#584).
    #[serde(default)]
    pub labels: Vec<String>,
    /// A comment this rule posts and keeps current while it matches (#596),
    /// rendered from a `[review.comments.<name>]` template.
    #[serde(default)]
    pub comment: Option<crate::RuleComment>,
    /// Smallest measured size tier (`trivial`, `normal`, `large`).
    #[serde(default)]
    pub min_tier: Option<String>,
    /// Largest measured size tier.
    #[serde(default)]
    pub max_tier: Option<String>,
    /// Size bounds, each inclusive, against the measured size.
    #[serde(default)]
    pub min_files: Option<u64>,
    #[serde(default)]
    pub max_files: Option<u64>,
    #[serde(default)]
    pub min_churn: Option<u64>,
    #[serde(default)]
    pub max_churn: Option<u64>,
    /// Measured signals that must all be set.
    #[serde(default)]
    pub signals: Vec<String>,
    /// Measured signals none of which may be set.
    #[serde(default)]
    pub none_of_signals: Vec<String>,
    /// `[review.boundaries]` groups of which the change touches at least one.
    #[serde(default)]
    pub groups_any: Vec<String>,
    /// `[review.boundaries]` groups the change must touch all of.
    #[serde(default)]
    pub groups_all: Vec<String>,
    /// Lifecycle transitions this rule fires on. Empty means any.
    #[serde(default)]
    pub on: Vec<ReviewTrigger>,
    /// Glob-ish path patterns; matching any one satisfies the condition.
    #[serde(default)]
    pub paths: Vec<String>,
    /// `Surface:` values that satisfy the condition.
    #[serde(default)]
    pub surfaces: Vec<String>,
    /// `Area:` values that satisfy the condition.
    #[serde(default)]
    pub areas: Vec<String>,
    /// Minimum declared risk, compared by [`risk_rank`].
    #[serde(default)]
    pub min_risk: Option<String>,
    /// Only when the change comes from a fork.
    #[serde(default)]
    pub from_fork: Option<bool>,
    /// Only when the author has not landed here before.
    #[serde(default)]
    pub first_time_contributor: Option<bool>,
    /// Only when a model declared itself the author (`true`), or only when none
    /// did (`false`).
    ///
    /// Reads the `Model:` trailer, which is a declaration rather than a
    /// detection: `true` means "somebody said a model wrote this", and it is
    /// deliberately not the same claim as "a model wrote this". A rule may
    /// therefore only ever *add* a review on the strength of it, which is the
    /// same floor every other condition here obeys.
    #[serde(default)]
    pub authored_by_model: Option<bool>,
    /// Only when the declared model is one of these, compared case-insensitively.
    ///
    /// Narrower than `authored_by_model` and for the one case that needs it: a
    /// reviewer running the model that wrote the code shares its blind spots
    /// exactly where review is supposed to be independent, so a repository that
    /// reviews with one model can name it here and route those changes
    /// elsewhere.
    #[serde(default)]
    pub models: Vec<String>,
}

/// What makes a completed review stale for one dimension.
///
/// One rule for every dimension is the thing this exists to stop. When the base
/// moves, what a *code* diff means changes -- the same lines now sit on top of
/// code the reviewer never saw. A *security* finding surface is mostly the
/// head's own content, and advancing the base does not retroactively introduce
/// a vulnerability into code already reviewed at that exact SHA. Forcing both
/// dimensions onto whichever rule is stricter is what left `Aeptus/mockup`'s
/// PR #619 permanently unmergeable on 2026-09-11: it had a full security review
/// bound to its current head, and the only way to clear the flag was a re-run
/// the provider's exhausted quota could not serve (#172).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ReviewFreshness {
    /// A review stays valid until the head SHA changes.
    ///
    /// The default, and the rule every dimension has followed since the router
    /// existed -- so a repository that does not write this key keeps exactly
    /// today's behaviour.
    #[default]
    Head,
    /// The head SHA changing invalidates, and so does the base commit moving.
    ///
    /// Opt-in, and worth declaring for `code`. The cost is real: every merge
    /// into the base branch invalidates every open pull request's review, which
    /// on a busy trunk can be more re-reviews than the quota affords. That is
    /// the trade the operator is making, and why it is not the default.
    HeadAndBase,
}

/// How much may be spent, and how often.
///
/// This is the half that keeps a rich predicate set from becoming a quota
/// bonfire. Predicates decide what a change deserves; this decides what it gets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSchedule {
    /// Minimum gap between two reviews of one type on one pull request.
    #[serde(default)]
    pub debounce_seconds: u64,
    /// Cap on reviews of one type per pull request. `0` means no cap.
    ///
    /// The bound that matters on a long-lived branch: without it a pull request
    /// with forty pushes spends forty security reviews and starves every other
    /// pull request in the repository.
    #[serde(default)]
    pub max_per_pull_request: u32,
    /// Re-review when the head moves even if the cap is reached.
    ///
    /// Off by default: the cap exists precisely to survive an active branch.
    #[serde(default)]
    pub always_on_new_head: bool,
    /// What invalidates a completed review of this dimension.
    ///
    /// Per dimension because that is the whole point: an operator who has to
    /// apply one rule to every dimension ends up applying the strictest one,
    /// and then reaches for a blanket override to escape it.
    #[serde(default)]
    pub freshness: ReviewFreshness,
}

/// The `[review.trigger]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewTriggerPolicy {
    #[serde(default = "default_trigger_schema_version")]
    pub schema_version: u32,
    /// Default off, like every other opt-in broker surface: a repository that
    /// has not asked for this keeps provider behaviour byte-for-byte.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub rule: Vec<ReviewTriggerRule>,
    #[serde(default)]
    pub schedule: BTreeMap<ReviewType, ReviewSchedule>,
    /// Schedule for a type with no entry in `schedule`.
    #[serde(default)]
    pub default_schedule: ReviewSchedule,
    /// Review pull requests whose head lives in a different repository.
    ///
    /// Off by default. A fork's diff is written by someone with no standing in
    /// this repository, and a Chau7 reviewer reads that diff from a checkout on
    /// the operator's machine, as the operator. Text in the diff is therefore
    /// input to an agent -- the classic prompt-injection shape -- and the only
    /// defence that holds whatever the reviewer's sandbox turns out to allow is
    /// not starting it. A repository that wants fork review says so here, and
    /// every other rule, `from_fork` included, then applies unchanged.
    #[serde(default)]
    pub include_forks: bool,
    /// `[review.comments.<name>]`, read beside this table: the templates a
    /// rule's `comment` renders (#596).
    #[serde(skip)]
    pub comment_templates: BTreeMap<String, crate::CommentTemplate>,
}

/// Why a fork's pull request was not reviewed, in the decision's own words.
///
/// Spelled out rather than left as an empty eligibility list: "no review
/// needed" and "a review was needed and deliberately withheld" must not look
/// the same to an operator reading the tick.
pub const FORK_EXCLUDED_WHY: &str = "pull request is from a fork; fork pull requests are not \
     reviewed unless `[review.trigger] include_forks = true`, because their diff is untrusted \
     input to a reviewer running on this machine";

/// Why a review waits when the provider did not say whether the pull request is
/// a fork's: reviewing it as ours or settling it as a fork's would both be
/// guesses, and the next run that reads the answer decides.
pub const FORK_UNKNOWN_WHY: &str = "whether the pull request comes from a fork could not be read, \
     and fork pull requests are not reviewed unless `[review.trigger] include_forks = true`; run \
     the review again";

/// Why a policy could not be used. Each names what an operator must change.
#[derive(Debug, thiserror::Error)]
pub enum ReviewTriggerError {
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
        "{path}: review.trigger schema_version {found} is newer than this broker understands \
         ({supported}); upgrade aethyme or pin the policy"
    )]
    UnsupportedSchema {
        path: String,
        found: u32,
        supported: u32,
    },
    #[error(
        "{path}: review.trigger rule {index} does nothing; give it `require`, `waive`, \
         `labels` or `comment`"
    )]
    RuleRequiresNothing { path: String, index: usize },
    #[error("{path}: review.trigger rule {index}: {reason}")]
    InvalidRule {
        path: String,
        index: usize,
        reason: String,
    },
    #[error("{path}: review.comments.{name}: {reason}")]
    InvalidCommentTemplate {
        path: String,
        name: String,
        reason: String,
    },
    #[error(
        "{path}: review.trigger rule {index} waits for `{trigger}`, which no tick can \
         report; remove it from `on` or the rule will never fire"
    )]
    RuleWaitsForever {
        path: String,
        index: usize,
        trigger: &'static str,
    },
}

// ---------------------------------------------------------------------------
// Matching
// ---------------------------------------------------------------------------

/// One review type a change was found to need, and what asked for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EligibleReview {
    pub review_type: ReviewType,
    /// Rule names, or `author declaration`, in the order they were found.
    pub because: Vec<String>,
    /// Needed, and withheld by policy rather than by cost -- today only a fork
    /// pull request under the default `include_forks = false`. [`schedule`]
    /// turns it into a `Skip` carrying this reason, so the rules that matched
    /// stay visible next to the reason nothing was spent on them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded: Option<String>,
    /// Needed, and waiting because the fact that decides whether policy
    /// withholds it was not read. [`schedule`] turns it into a `Defer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undetermined: Option<String>,
}

/// Signals that forbid an automatic waiver, whatever a rule says (#584).
///
/// Enforced by the broker, not by configuration: a change from a fork or a
/// first-time contributor, one that touches a cross-process contract (or whose
/// contract scan could not run), gate or review policy, a workflow, or a
/// sensitive path always keeps every review it would otherwise get.
pub const AUTO_WAIVE_GUARDED_SIGNALS: &[&str] = &[
    "from_fork",
    "first_time_contributor",
    "contract_surface",
    "gate_policy",
    "workflows",
    "sensitive_paths",
];

/// One automatic waiver a rule asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedWaiver {
    pub review_type: ReviewType,
    /// The rule that asked for it.
    pub rule: String,
    /// The reason written into the waiver, naming the rule and the measured
    /// values.
    pub reason: String,
}

/// A waiver a rule asked for and the broker refused, with why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedWaiver {
    pub review_type: ReviewType,
    pub rule: String,
    pub why: String,
}

/// One extra label a rule asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleLabel {
    pub label: String,
    pub rule: String,
}

/// What the matching rules ask for beyond reviews: waivers and labels.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RuleActions {
    pub waivers: Vec<PlannedWaiver>,
    pub refused_waivers: Vec<RefusedWaiver>,
    pub labels: Vec<RuleLabel>,
    /// Labels of rules that may match, on a fact nobody read. Kept where the
    /// pull request already carries them and not added where it does not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undetermined_labels: Vec<RuleLabel>,
}

/// A declared classification that its own diff does not support.
///
/// Not an error and not a veto -- the union rule already makes a wrong
/// declaration harmless. It is reported because a mismatch is evidence about
/// the author: a change declared `frontend` that edits the broker crate is
/// either a mistake worth fixing or a signal worth looking at, and neither is
/// visible if the declaration is silently overridden.
///
/// Checked against paths rather than by asking a model, so it costs nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassificationConflict {
    pub declared_area: String,
    pub contradicted_by: Vec<String>,
}

// ---------------------------------------------------------------------------
// Scheduling
// ---------------------------------------------------------------------------

/// What has already been spent on one review type for one pull request.
///
/// Supplied by the caller from the review record rather than read here, so the
/// scheduling decision stays a pure function like the eligibility one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewSpend {
    /// Reviews of this type already requested for this pull request.
    pub requested_count: u32,
    /// When the most recent one was requested.
    pub last_requested_ms: Option<i64>,
    /// The commit the most recent one was bound to.
    pub last_requested_commit: Option<String>,
    /// The base commit the most recent one was requested against.
    ///
    /// `None` for a row written before the ledger recorded one, and read as
    /// "cannot prove the base is unchanged" rather than "unchanged": under
    /// `head_and_base` that costs one re-review and never passes a stale one.
    pub last_requested_base: Option<String>,
}

/// What to do about one eligible review type, now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ReviewTriggerDecision {
    /// Spend a review now.
    Request {
        review_type: ReviewType,
        because: Vec<String>,
    },
    /// Eligible, but not now. Distinct from `Skip` because a deferred review is
    /// one the next tick should reconsider, and a skipped one is settled.
    Defer {
        review_type: ReviewType,
        why: String,
        retry_after_ms: Option<i64>,
    },
    /// Eligible, and deliberately not going to happen for this change.
    Skip {
        review_type: ReviewType,
        why: String,
    },
}

impl From<aethyme_config::ConfigSourceError> for ReviewTriggerError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(paths: &[&str]) -> ChangeFacts {
        ChangeFacts {
            trigger: Some(ReviewTrigger::PullRequestOpened),
            paths: paths.iter().map(|p| p.to_string()).collect(),
            classification: CommitClassification::default(),
            paths_complete: true,
            from_fork: Some(false),
            first_time_contributor: Some(false),
            authored_by_model: None,
            change: None,
        }
    }

    fn rule(name: &str, require: &[&str]) -> ReviewTriggerRule {
        ReviewTriggerRule {
            name: Some(name.to_string()),
            require: require.iter().map(|t| t.to_string()).collect(),
            on: Vec::new(),
            paths: Vec::new(),
            surfaces: Vec::new(),
            areas: Vec::new(),
            min_risk: None,
            from_fork: None,
            first_time_contributor: None,
            authored_by_model: None,
            models: Vec::new(),
            ..Default::default()
        }
    }

    fn enabled(rules: Vec<ReviewTriggerRule>) -> ReviewTriggerPolicy {
        ReviewTriggerPolicy {
            enabled: true,
            rule: rules,
            ..Default::default()
        }
    }

    // -- trailers ----------------------------------------------------------

    #[test]
    fn the_model_that_wrote_a_change_is_declared_not_guessed() {
        // `Co-Authored-By` is the lookalike, and deliberately not what this
        // reads: it is written by convention, carries a display name rather
        // than an identifier, and appears on commits a model only helped with.
        let parsed = parse_classification(
            "feat(x): y\n\nCo-Authored-By: Claude Opus 5 <noreply@anthropic.com>\n",
        );
        assert_eq!(parsed.model, None);

        let parsed = parse_classification("feat(x): y\n\nModel: claude-opus-5\n");
        assert_eq!(parsed.model.as_deref(), Some("claude-opus-5"));
    }

    #[test]
    fn the_first_commit_to_name_a_model_is_the_one_that_counts() {
        // Commits merge oldest-first, and a later commit that names a
        // different model must not be able to relabel work somebody already
        // declared -- the same direction `Risk:` escalates in.
        let merged = CommitClassification::merge([
            parse_classification("feat(x): first\n\nModel: claude-opus-5\n"),
            parse_classification("fix(x): second\n\nModel: something-else\n"),
        ]);
        assert_eq!(merged.model.as_deref(), Some("claude-opus-5"));

        // Silence in a later commit is not a retraction.
        let merged = CommitClassification::merge([
            parse_classification("feat(x): first\n\nModel: claude-opus-5\n"),
            parse_classification("fix(x): second\n"),
        ]);
        assert_eq!(merged.model.as_deref(), Some("claude-opus-5"));
    }

    #[test]
    fn a_declared_model_is_not_counted_as_a_classification() {
        // `is_empty` gates diff-conflict detection, and nothing in a diff can
        // contradict a claim about who wrote it. Counting `model` would make
        // every model-authored change look classified when it declared nothing
        // a rule can act on.
        let parsed = parse_classification("feat(x): y\n\nModel: claude-opus-5\n");
        assert!(parsed.is_empty());
    }

    #[test]
    fn a_rule_can_require_that_a_model_declared_itself_the_author() {
        let mut needs_independence = rule("model-authored", &["independent"]);
        needs_independence.authored_by_model = Some(true);
        let policy = enabled(vec![needs_independence]);

        let mut authored = facts(&["src/a.rs"]);
        authored.authored_by_model = Some("claude-opus-5".into());
        assert_eq!(eligible_types(&policy, &authored).len(), 1);

        // Silence is not a denial and not a claim: the rule simply does not
        // match, which is why it may only ever add a review.
        assert!(eligible_types(&policy, &facts(&["src/a.rs"])).is_empty());
    }

    #[test]
    fn a_rule_can_name_the_model_it_will_not_let_review_its_own_output() {
        let mut avoid = rule("not-by-itself", &["security"]);
        avoid.models = vec!["Claude-Opus-5".into()];
        let policy = enabled(vec![avoid]);

        let mut same = facts(&["src/a.rs"]);
        same.authored_by_model = Some("claude-opus-5".into());
        assert_eq!(
            eligible_types(&policy, &same).len(),
            1,
            "the trailer's casing is the author's choice, not a condition"
        );

        let mut other = facts(&["src/a.rs"]);
        other.authored_by_model = Some("some-other-model".into());
        assert!(eligible_types(&policy, &other).is_empty());
        assert!(eligible_types(&policy, &facts(&["src/a.rs"])).is_empty());
    }

    #[test]
    fn trailers_are_read_from_anywhere_in_the_body() {
        // This repository's commit convention puts Problem/Decision/Rationale/
        // Validation sections after the subject, which breaks git's "trailers
        // live in the last paragraph" rule. A parser that honoured that rule
        // would read nothing from any commit we actually write.
        let message = "feat(broker): add trigger policy\n\n\
             Area: backend\n\n\
             Problem: reviews fire on every push.\n\n\
             Decision: split eligibility from scheduling.\n\n\
             Surface: auth\n\
             Risk: high\n";
        let parsed = parse_classification(message);
        assert!(parsed.areas.contains("backend"));
        assert!(parsed.surfaces.contains("auth"));
        assert_eq!(parsed.risk.as_deref(), Some("high"));
    }

    #[test]
    fn prose_containing_a_colon_is_not_a_trailer() {
        let parsed = parse_classification("fix: thing\n\nWe decided this: the area is backend.\n");
        assert!(parsed.is_empty(), "prose parsed as {parsed:?}");
    }

    #[test]
    fn a_comma_separated_trailer_yields_several_values() {
        let parsed = parse_classification("feat: x\n\nArea: Backend, Infra\n");
        assert!(parsed.areas.contains("backend") && parsed.areas.contains("infra"));
    }

    #[test]
    fn merging_takes_the_union_and_the_highest_risk() {
        let merged = CommitClassification::merge([
            parse_classification("feat: a\n\nArea: backend\nRisk: low\n"),
            parse_classification("feat: b\n\nArea: frontend\nRisk: high\n"),
        ]);
        assert!(merged.areas.contains("backend") && merged.areas.contains("frontend"));
        assert_eq!(merged.risk.as_deref(), Some("high"));
    }

    #[test]
    fn an_unrecognised_risk_outranks_low_but_not_high() {
        // A typo must escalate, not silently downgrade: `Risk: hgih` should
        // cost a review, never remove one.
        assert!(risk_rank("hgih") > risk_rank("low"));
        assert!(risk_rank("hgih") < risk_rank("high"));
    }

    // -- eligibility -------------------------------------------------------

    #[test]
    fn a_disabled_policy_is_eligible_for_nothing() {
        let mut policy = enabled(vec![rule("all", &["code"])]);
        policy.enabled = false;
        assert!(eligible_types(&policy, &facts(&["src/lib.rs"])).is_empty());
    }

    #[test]
    fn a_rule_with_no_conditions_matches_every_change() {
        let policy = enabled(vec![rule("always", &["code"])]);
        let found = eligible_types(&policy, &facts(&["README.md"]));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].review_type, "code");
        assert_eq!(found[0].because, vec!["always".to_string()]);
    }

    #[test]
    fn conditions_of_different_kinds_must_all_hold() {
        let mut narrow = rule("auth-backend", &["security"]);
        narrow.paths = vec!["crates/**".to_string()];
        narrow.surfaces = vec!["auth".to_string()];
        let policy = enabled(vec![narrow]);

        // Path matches, surface does not.
        assert!(eligible_types(&policy, &facts(&["crates/broker/src/lib.rs"])).is_empty());

        let mut both = facts(&["crates/broker/src/lib.rs"]);
        both.classification.surfaces.insert("auth".to_string());
        assert_eq!(eligible_types(&policy, &both).len(), 1);
    }

    #[test]
    fn a_declaration_escalates_but_cannot_waive() {
        let mut security = rule("touches-auth", &["security"]);
        security.paths = vec!["src/auth/**".to_string()];
        let policy = enabled(vec![security]);

        // Declaring a harmless area does not remove the path-derived review.
        let mut evasive = facts(&["src/auth/login.rs"]);
        evasive.classification.areas.insert("docs".to_string());
        evasive.classification.risk = Some("none".to_string());
        let found = eligible_types(&policy, &evasive);
        assert_eq!(
            found
                .iter()
                .map(|e| e.review_type.as_str())
                .collect::<Vec<_>>(),
            ["security"]
        );

        // Asking for one the rules did not require still gets it.
        let mut asking = facts(&["README.md"]);
        asking
            .classification
            .requested
            .insert("security".to_string());
        let found = eligible_types(&policy, &asking);
        assert_eq!(found[0].because, vec!["author declaration".to_string()]);
    }

    #[test]
    fn several_rules_requiring_one_type_all_appear_in_the_reason() {
        let mut by_path = rule("by-path", &["security"]);
        by_path.paths = vec!["src/auth/**".to_string()];
        let mut by_fork = rule("by-fork", &["security"]);
        by_fork.from_fork = Some(true);
        let mut policy = enabled(vec![by_path, by_fork]);
        policy.include_forks = true;

        let mut change = facts(&["src/auth/login.rs"]);
        change.from_fork = Some(true);
        let found = eligible_types(&policy, &change);
        assert_eq!(found.len(), 1, "one type, not one per rule");
        assert_eq!(
            found[0].because,
            vec!["by-path".to_string(), "by-fork".to_string()]
        );
    }

    // ----- #584: classification conditions and actions -----------------------

    fn measured(
        paths: &[(&str, u64)],
        configure: impl FnOnce(&mut crate::ChangeInputs),
    ) -> ChangeFacts {
        let mut inputs = crate::ChangeInputs {
            files: paths
                .iter()
                .map(|(path, lines)| crate::ChangedFile {
                    path: path.to_string(),
                    old_path: None,
                    added: Some(*lines),
                    deleted: Some(0),
                })
                .collect(),
            contract_symbols: Some(Vec::new()),
            generated: Some(BTreeSet::new()),
            from_fork: Some(false),
            first_time_contributor: Some(false),
            files_complete: true,
            ..Default::default()
        };
        configure(&mut inputs);
        let mut change = facts(&paths.iter().map(|(path, _)| *path).collect::<Vec<_>>());
        change.from_fork = inputs.from_fork;
        change.first_time_contributor = inputs.first_time_contributor;
        change.paths_complete = inputs.files_complete;
        let policy = crate::ChangeClassificationPolicy {
            sensitive_paths: vec!["src/auth/**".into()],
            ..Default::default()
        };
        change.change = Some(crate::classify_change(&policy, &inputs));
        change
    }

    fn waive_trivial_code() -> ReviewTriggerRule {
        ReviewTriggerRule {
            name: Some("trivial-code".into()),
            waive: vec!["code".into()],
            max_tier: Some("trivial".into()),
            ..Default::default()
        }
    }

    fn measured_with_boundaries(
        paths: &[(&str, u64)],
        evidence: crate::BoundaryEvidence,
    ) -> ChangeFacts {
        let inputs = crate::ChangeInputs {
            files: paths
                .iter()
                .map(|(path, lines)| crate::ChangedFile {
                    path: path.to_string(),
                    old_path: None,
                    added: Some(*lines),
                    deleted: Some(0),
                })
                .collect(),
            contract_symbols: Some(Vec::new()),
            generated: Some(BTreeSet::new()),
            from_fork: Some(false),
            first_time_contributor: Some(false),
            files_complete: true,
            boundary_evidence: evidence,
            ..Default::default()
        };
        let policy = crate::ChangeClassificationPolicy::from_toml_str(
            "[review.boundaries]\ngroups = { backend = [\"backend/**\"], \
             frontend = [\"frontend/**\"] }\n\
             exempt_labels = [\"exempt\"]\n",
            ".aethyme/config.toml",
        )
        .unwrap();
        let mut change = facts(&paths.iter().map(|(path, _)| *path).collect::<Vec<_>>());
        change.change = Some(crate::classify_change(&policy, &inputs));
        change
    }

    fn groups_rule(any: &[&str], all: &[&str]) -> ReviewTriggerRule {
        ReviewTriggerRule {
            name: Some("groups".into()),
            require: vec!["code".into()],
            groups_any: any.iter().map(|g| g.to_string()).collect(),
            groups_all: all.iter().map(|g| g.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn group_conditions_match_the_measured_groups() {
        let crossing = measured_with_boundaries(
            &[("backend/a.rs", 1), ("frontend/b.ts", 1)],
            Default::default(),
        );
        let backend_only = measured_with_boundaries(&[("backend/a.rs", 1)], Default::default());
        let none = measured_with_boundaries(&[("README.md", 1)], Default::default());
        let both = enabled(vec![groups_rule(&[], &["backend", "frontend"])]);
        assert_eq!(eligible_types(&both, &crossing).len(), 1);
        assert!(eligible_types(&both, &backend_only).is_empty());
        let either = enabled(vec![groups_rule(&["frontend", "mobile"], &[])]);
        assert_eq!(eligible_types(&either, &crossing).len(), 1);
        assert!(eligible_types(&either, &backend_only).is_empty());
        assert!(eligible_types(&either, &none).is_empty());
        // A group that is not configured never matches.
        let unknown = enabled(vec![groups_rule(&[], &["backend", "mobile"])]);
        assert!(eligible_types(&unknown, &crossing).is_empty());
        // Both conditions must hold when both are written.
        let combined = enabled(vec![groups_rule(&["frontend"], &["backend"])]);
        assert_eq!(eligible_types(&combined, &crossing).len(), 1);
        assert!(eligible_types(&combined, &backend_only).is_empty());
    }

    #[test]
    fn group_conditions_need_boundaries_and_stay_open_on_a_short_file_list() {
        let policy = enabled(vec![groups_rule(&["backend"], &[])]);
        assert!(eligible_types(&policy, &facts(&["backend/a.rs"])).is_empty());
        // Measured, but no `[review.boundaries]`: nothing to condition on.
        let plain = measured(&[("backend/a.rs", 1)], |_| {});
        assert!(eligible_types(&policy, &plain).is_empty());
        // Incomplete file list: another group may be touched, so the review is
        // asked for and says why.
        let mut partial = measured_with_boundaries(&[("backend/a.rs", 1)], Default::default());
        let change = partial.change.as_mut().unwrap();
        change.boundary.as_mut().unwrap().status = crate::BoundaryStatus::Unknown;
        partial.paths_complete = false;
        let eligible = eligible_types(&policy, &partial);
        assert_eq!(eligible.len(), 1, "{eligible:?}");
        assert!(
            eligible[0].because[0].contains("its complete file list"),
            "{eligible:?}"
        );
    }

    #[test]
    fn a_group_name_that_cannot_exist_is_rejected_at_load() {
        for bad in ["Backend", "", "a b"] {
            let rule = groups_rule(&[bad], &[]);
            assert!(
                rule.validate_classification_terms().is_err(),
                "{bad:?} accepted"
            );
        }
        assert!(
            groups_rule(&["backend"], &["front-end_2"])
                .validate_classification_terms()
                .is_ok()
        );
    }

    #[test]
    fn a_crossing_never_enables_an_automatic_waiver_even_when_exempt() {
        let policy = enabled(vec![waive_trivial_code()]);
        let allowed = measured_with_boundaries(&[("backend/a.rs", 1)], Default::default());
        let actions = rule_actions(&policy, &allowed, &eligible_types(&policy, &allowed));
        assert_eq!(actions.waivers.len(), 1, "control: {actions:?}");
        for evidence in [
            crate::BoundaryEvidence::default(),
            crate::BoundaryEvidence {
                labels: vec!["exempt".into()],
                trailer_reason: Some("generated".into()),
            },
        ] {
            let crossing =
                measured_with_boundaries(&[("backend/a.rs", 1), ("frontend/b.ts", 1)], evidence);
            let actions = rule_actions(&policy, &crossing, &eligible_types(&policy, &crossing));
            assert!(actions.waivers.is_empty(), "{actions:?}");
            assert_eq!(actions.refused_waivers.len(), 1, "{actions:?}");
            assert!(
                actions.refused_waivers[0].why.contains("crossed"),
                "{}",
                actions.refused_waivers[0].why
            );
        }
        // A waiver triggered by a crossing is itself refused.
        let by_crossing = enabled(vec![ReviewTriggerRule {
            name: Some("waive-on-crossing".into()),
            waive: vec!["code".into()],
            groups_all: vec!["backend".into(), "frontend".into()],
            ..Default::default()
        }]);
        let crossing = measured_with_boundaries(
            &[("backend/a.rs", 1), ("frontend/b.ts", 1)],
            Default::default(),
        );
        let actions = rule_actions(&by_crossing, &crossing, &[]);
        assert!(actions.waivers.is_empty());
        assert_eq!(actions.refused_waivers.len(), 1);
    }

    #[test]
    fn boundary_exempt_counts_only_in_the_final_trailer_block() {
        // A line quoted in the body, or sitting in a paragraph of prose, does
        // not exempt anything.
        for message in [
            "feat: x\n\nBoundary-Exempt: quoted in the body\n\nMore prose follows.\n",
            "feat: x\n\nBoundary-Exempt: first paragraph\nand then prose\n",
            "Boundary-Exempt: subject line\n",
            "feat: x\n\nNote: see below\nBoundary-Exempt: mixed with prose\nthis is prose\n",
        ] {
            assert_eq!(
                parse_classification(message).boundary_exempt,
                None,
                "{message:?}"
            );
        }
        // The final paragraph of `Key: value` lines does, after the sections
        // and alongside other trailers.
        let trailer = parse_classification(
            "fix(x): y\n\nProblem: p\n\nValidation: v\n\nBoundary-Exempt: generated client\n\
             Co-Authored-By: A <a@b.c>\n",
        );
        assert_eq!(trailer.boundary_exempt.as_deref(), Some("generated client"));
        // Other trailers are still read from anywhere in the body.
        let body = parse_classification("feat: x\n\nArea: backend\n\nprose here\n");
        assert!(body.areas.contains("backend"));
    }

    #[test]
    fn the_boundary_exempt_trailer_is_read_and_an_empty_reason_declares_nothing() {
        let parsed = parse_classification("feat: x\n\nBoundary-Exempt: generated client\n");
        assert_eq!(parsed.boundary_exempt.as_deref(), Some("generated client"));
        assert!(
            parse_classification("Boundary-Exempt:\n")
                .boundary_exempt
                .is_none()
        );
        assert!(
            parse_classification("Boundary-Exempt:   \n")
                .boundary_exempt
                .is_none()
        );
        let merged = CommitClassification::merge([
            parse_classification("a\n\nBoundary-Exempt: first"),
            parse_classification("b\n\nBoundary-Exempt: second"),
        ]);
        assert_eq!(merged.boundary_exempt.as_deref(), Some("first"));
        // Not a claim about the diff.
        assert!(parse_classification("Boundary-Exempt: x").is_empty());
    }

    #[test]
    fn tier_conditions_select_large_changes_only() {
        let policy = enabled(vec![ReviewTriggerRule {
            name: Some("large-code".into()),
            require: vec!["code".into()],
            min_tier: Some("large".into()),
            ..Default::default()
        }]);
        let large = measured(&[("src/a.rs", 2000)], |_| {});
        let small = measured(&[("src/a.rs", 5)], |_| {});
        assert_eq!(eligible_types(&policy, &large).len(), 1);
        assert!(eligible_types(&policy, &small).is_empty());
    }

    #[test]
    fn an_unmeasured_change_never_matches_a_classification_condition() {
        let policy = enabled(vec![waive_trivial_code()]);
        let unmeasured = facts(&["docs/a.md"]);
        let actions = rule_actions(&policy, &unmeasured, &[]);
        assert!(actions.waivers.is_empty());
        assert!(
            actions.refused_waivers.is_empty(),
            "the rule did not match at all"
        );
    }

    #[test]
    fn a_trivial_change_is_auto_waived_with_a_reason_naming_the_rule_and_size() {
        let policy = enabled(vec![waive_trivial_code()]);
        let change = measured(&[("docs/a.md", 3)], |_| {});
        let actions = rule_actions(&policy, &change, &eligible_types(&policy, &change));
        assert_eq!(actions.waivers.len(), 1, "{actions:?}");
        let waiver = &actions.waivers[0];
        assert_eq!(waiver.review_type, "code");
        assert!(
            waiver.reason.contains("`trivial-code`"),
            "{}",
            waiver.reason
        );
        assert!(
            waiver.reason.contains("1 files, 3 changed lines"),
            "{}",
            waiver.reason
        );
        // A larger change does not match `max_tier = "trivial"`.
        let normal = measured(&[("docs/a.md", 200)], |_| {});
        assert!(rule_actions(&policy, &normal, &[]).waivers.is_empty());
    }

    #[test]
    fn every_guarded_signal_refuses_an_auto_waiver() {
        let policy = enabled(vec![waive_trivial_code()]);
        let cases: Vec<(&str, ChangeFacts)> = vec![
            (
                "from_fork",
                measured(&[("docs/a.md", 1)], |i| i.from_fork = Some(true)),
            ),
            (
                "first_time_contributor",
                measured(&[("docs/a.md", 1)], |i| {
                    i.first_time_contributor = Some(true)
                }),
            ),
            (
                "contract_surface",
                measured(&[("docs/a.md", 1)], |i| {
                    i.contract_symbols = Some(vec!["check-contract".into()])
                }),
            ),
            (
                "contract_surface",
                measured(&[("docs/a.md", 1)], |i| i.contract_symbols = None),
            ),
            (
                "gate_policy",
                measured(&[(".aethyme/gates.toml", 1)], |_| {}),
            ),
            (
                "workflows",
                measured(&[(".github/workflows/ci.yml", 1)], |_| {}),
            ),
            (
                "sensitive_paths",
                measured(&[("src/auth/token.rs", 1)], |_| {}),
            ),
        ];
        for (signal, change) in cases {
            let actions = rule_actions(&policy, &change, &[]);
            assert!(actions.waivers.is_empty(), "{signal}: {actions:?}");
            assert_eq!(actions.refused_waivers.len(), 1, "{signal}: {actions:?}");
            assert!(
                actions.refused_waivers[0].why.contains(signal),
                "{signal}: {}",
                actions.refused_waivers[0].why
            );
        }
    }

    #[test]
    fn an_undetermined_input_refuses_the_waiver() {
        let policy = enabled(vec![waive_trivial_code()]);
        for (what, change) in [
            (
                "from_fork",
                measured(&[("docs/a.md", 1)], |i| i.from_fork = None),
            ),
            (
                "workflows",
                measured(&[("docs/a.md", 1)], |i| i.files_complete = false),
            ),
            (
                "generated_attributes",
                measured(&[("docs/a.md", 1)], |i| i.generated = None),
            ),
        ] {
            let actions = rule_actions(&policy, &change, &[]);
            assert!(actions.waivers.is_empty(), "{what}: {actions:?}");
            assert!(
                actions.refused_waivers[0].why.contains(what),
                "{what}: {}",
                actions.refused_waivers[0].why
            );
        }
    }

    #[test]
    fn an_invalid_rule_built_without_load_cannot_waive() {
        let mut wildcard = waive_trivial_code();
        wildcard.waive = vec!["*".into()];
        let policy = enabled(vec![wildcard]);
        let change = measured(&[("docs/a.md", 1)], |_| {});
        let actions = rule_actions(&policy, &change, &[]);
        assert!(actions.waivers.is_empty(), "{actions:?}");
        assert!(actions.refused_waivers[0].why.contains("invalid"));
    }

    #[test]
    fn require_beats_waive_for_the_same_dimension() {
        let policy = enabled(vec![rule("always-code", &["code"]), waive_trivial_code()]);
        let change = measured(&[("docs/a.md", 2)], |_| {});
        let eligible = eligible_types(&policy, &change);
        let actions = rule_actions(&policy, &change, &eligible);
        assert!(actions.waivers.is_empty(), "{actions:?}");
        assert!(
            actions.refused_waivers[0]
                .why
                .contains("require beats waive")
        );
    }

    #[test]
    fn signal_conditions_and_labels() {
        let policy = enabled(vec![ReviewTriggerRule {
            name: Some("flag-deps".into()),
            labels: vec!["deps-changed".into()],
            signals: vec!["dependency_manifest".into()],
            ..Default::default()
        }]);
        let deps = measured(&[("Cargo.toml", 1)], |_| {});
        let plain = measured(&[("src/a.rs", 1)], |_| {});
        assert_eq!(rule_actions(&policy, &deps, &[]).labels.len(), 1);
        assert!(rule_actions(&policy, &plain, &[]).labels.is_empty());
    }

    #[test]
    fn a_rule_may_not_write_a_label_that_exempts_a_boundary() {
        for (rule_label, projection) in [
            ("boundary-exempt", ""),
            ("Boundary-Exempt", ""),
            ("boundary-exempt", "[review.projection]\nenabled = true\n"),
            (
                "legit",
                "[review.projection]\nenabled = true\nlabel_prefix = \"x/\"\n",
            ),
        ] {
            let exempt = if rule_label == "legit" {
                "x/legit"
            } else {
                "aethyme/boundary-exempt"
            };
            let text = format!(
                "[review.boundaries]\ngroups = {{ a = [\"a/**\"] }}\nexempt_labels = [\"{exempt}\"]\n\
                 {projection}[review.trigger]\nenabled = true\n[[review.trigger.rule]]\n\
                 labels = [\"{rule_label}\"]\n"
            );
            let error = ReviewTriggerPolicy::from_toml_str(&text, "config.toml").unwrap_err();
            assert!(
                error.to_string().contains("exempt_labels"),
                "{rule_label}: {error}"
            );
        }
        // An unrelated label is still fine.
        ReviewTriggerPolicy::from_toml_str(
            "[review.boundaries]\ngroups = { a = [\"a/**\"] }\n\
             exempt_labels = [\"aethyme/boundary-exempt\"]\n[review.trigger]\nenabled = true\n\
             [[review.trigger.rule]]\nlabels = [\"deps-changed\"]\n",
            "config.toml",
        )
        .unwrap();
    }

    #[test]
    fn invalid_classification_terms_are_rejected_at_load() {
        for (body, needle) in [
            ("waive = [\"*\"]", "no wildcard"),
            ("waive = [\"code\"]\nmax_tier = \"tiny\"", "not a tier"),
            ("labels = [\"x\"]\nsignals = [\"nope\"]", "unknown signal"),
            (
                "waive = [\"code\"]\nsignals = [\"workflows\"]",
                "can never waive",
            ),
            ("labels = [\"has space\"]", "may only use"),
        ] {
            let error = ReviewTriggerPolicy::from_toml_str(
                &format!("[review.trigger]\nenabled = true\n[[review.trigger.rule]]\n{body}\n"),
                "config.toml",
            )
            .unwrap_err();
            assert!(error.to_string().contains(needle), "{body}: {error}");
        }
        // A rule with only `labels` or only `waive` is valid.
        ReviewTriggerPolicy::from_toml_str(
            "[review.trigger]\nenabled = true\n[[review.trigger.rule]]\nlabels = [\"x\"]\n",
            "config.toml",
        )
        .unwrap();
    }

    fn fork_change() -> ChangeFacts {
        let mut change = facts(&["src/auth/login.rs"]);
        change.from_fork = Some(true);
        change.classification.requested.insert("code".to_string());
        change
    }

    /// M5: a fork's diff is untrusted input to an agent holding the operator's
    /// machine. Matching rules and author declarations are both withheld, and
    /// the decision says why rather than reading as "nothing needed".
    #[test]
    fn a_fork_pull_request_is_excluded_by_default_and_says_why() {
        let mut by_path = rule("by-path", &["security"]);
        by_path.paths = vec!["src/auth/**".to_string()];
        let policy = enabled(vec![by_path]);

        let found = eligible_types(&policy, &fork_change());
        assert_eq!(found.len(), 2, "matching is still reported: {found:?}");
        for eligible in &found {
            assert_eq!(eligible.excluded.as_deref(), Some(FORK_EXCLUDED_WHY));
        }
        let decisions = decide(&policy, &fork_change(), &BTreeMap::new(), "h", None, 0);
        assert_eq!(decisions.len(), 2);
        for decision in &decisions {
            match decision {
                ReviewTriggerDecision::Skip { why, .. } => {
                    assert!(why.contains("include_forks = true"), "{why}");
                    assert!(why.contains("fork"), "{why}");
                }
                other => panic!("a fork must not be reviewed by default: {other:?}"),
            }
        }

        // The same change from a branch in this repository is reviewed.
        let mut local = fork_change();
        local.from_fork = Some(false);
        assert!(
            decide(&policy, &local, &BTreeMap::new(), "h", None, 0)
                .iter()
                .all(|decision| matches!(decision, ReviewTriggerDecision::Request { .. }))
        );
    }

    /// Not knowing whose pull request it is neither spends a review on it nor
    /// settles it: the decision waits, and the read that answers decides.
    #[test]
    fn an_unread_fork_status_defers_the_review_until_it_is_read() {
        let mut change = fork_change();
        change.from_fork = None;
        let mut policy = enabled(vec![rule("always", &["code"])]);
        let decisions = decide(&policy, &change, &BTreeMap::new(), "h", None, 0);
        assert!(
            matches!(
                &decisions[..],
                [ReviewTriggerDecision::Defer { why, .. }] if why.contains("run the review again")
            ),
            "{decisions:?}"
        );

        policy.include_forks = true;
        let decisions = decide(&policy, &change, &BTreeMap::new(), "h", None, 0);
        assert!(
            matches!(&decisions[..], [ReviewTriggerDecision::Request { .. }]),
            "{decisions:?}"
        );
    }

    /// Every condition a missing fact can decide: a rule that requires a
    /// review keeps requiring it, and the same rule never waives or labels.
    #[test]
    fn a_rule_an_unread_fact_decides_requires_but_never_waives_or_labels() {
        type Rule = ReviewTriggerRule;
        let conditions: Vec<(&str, Rule, ChangeFacts)> = vec![
            (
                "author",
                Rule {
                    first_time_contributor: Some(true),
                    ..Default::default()
                },
                measured(&[("docs/a.md", 1)], |i| i.first_time_contributor = None),
            ),
            (
                "path",
                Rule {
                    paths: vec!["src/auth/**".into()],
                    ..Default::default()
                },
                measured(&[("docs/a.md", 1)], |i| i.files_complete = false),
            ),
            (
                "size",
                Rule {
                    min_files: Some(2),
                    ..Default::default()
                },
                measured(&[("docs/a.md", 1)], |i| i.files_complete = false),
            ),
            (
                "signal",
                Rule {
                    none_of_signals: vec!["workflows".into()],
                    ..Default::default()
                },
                measured(&[("docs/a.md", 1)], |i| i.files_complete = false),
            ),
        ];
        for (what, condition, change) in conditions {
            let policy = enabled(vec![Rule {
                name: Some("r".into()),
                require: vec!["security".into()],
                waive: vec!["code".into()],
                labels: vec!["l".into()],
                ..condition
            }]);
            let eligible = eligible_types(&policy, &change);
            assert_eq!(eligible.len(), 1, "{what}");
            assert!(
                eligible[0].because[0].contains("not read"),
                "{what}: {eligible:?}"
            );
            let actions = rule_actions(&policy, &change, &eligible);
            assert!(actions.waivers.is_empty(), "{what}: {actions:?}");
            assert!(actions.labels.is_empty(), "{what}: {actions:?}");
            assert_eq!(actions.undetermined_labels.len(), 1, "{what}: {actions:?}");
        }
        // A condition that certainly fails settles the rule whatever is unread.
        let settled = enabled(vec![Rule {
            require: vec!["security".into()],
            paths: vec!["src/auth/**".into()],
            first_time_contributor: Some(true),
            ..Default::default()
        }]);
        let change = measured(&[("docs/a.md", 1)], |i| i.first_time_contributor = None);
        assert!(eligible_types(&settled, &change).is_empty());
    }

    #[test]
    fn include_forks_reviews_a_fork_like_any_other_change() {
        let mut by_path = rule("by-path", &["security"]);
        by_path.paths = vec!["src/auth/**".to_string()];
        let mut policy = enabled(vec![by_path]);
        policy.include_forks = true;

        let found = eligible_types(&policy, &fork_change());
        assert!(found.iter().all(|eligible| eligible.excluded.is_none()));
        let decisions = decide(&policy, &fork_change(), &BTreeMap::new(), "h", None, 0);
        assert_eq!(decisions.len(), 2);
        assert!(
            decisions
                .iter()
                .all(|decision| matches!(decision, ReviewTriggerDecision::Request { .. })),
            "{decisions:?}"
        );
    }

    #[test]
    fn include_forks_parses_from_the_trigger_table_and_defaults_off() {
        let temp = tempfile::tempdir().unwrap();
        write_config(temp.path(), "[review.trigger]\nenabled = true\n");
        assert!(
            !ReviewTriggerPolicy::load(temp.path())
                .unwrap()
                .include_forks
        );
        write_config(
            temp.path(),
            "[review.trigger]\nenabled = true\ninclude_forks = true\n",
        );
        assert!(
            ReviewTriggerPolicy::load(temp.path())
                .unwrap()
                .include_forks
        );
    }

    #[test]
    fn min_risk_compares_by_rank_not_by_string() {
        let mut risky = rule("risky", &["security"]);
        risky.min_risk = Some("high".to_string());
        let policy = enabled(vec![risky]);

        let mut low = facts(&["src/lib.rs"]);
        low.classification.risk = Some("low".to_string());
        assert!(eligible_types(&policy, &low).is_empty());

        let mut critical = facts(&["src/lib.rs"]);
        critical.classification.risk = Some("critical".to_string());
        assert_eq!(eligible_types(&policy, &critical).len(), 1);
    }

    #[test]
    fn a_trigger_condition_narrows_to_the_named_triggers() {
        let mut on_open = rule("on-open", &["code"]);
        on_open.on = vec![
            ReviewTrigger::PullRequestOpened,
            ReviewTrigger::ReadyForReview,
        ];
        let policy = enabled(vec![on_open]);

        let mut pushed = facts(&["src/lib.rs"]);
        pushed.trigger = Some(ReviewTrigger::AdditionalCommit);
        assert!(eligible_types(&policy, &pushed).is_empty());
        assert_eq!(eligible_types(&policy, &facts(&["src/lib.rs"])).len(), 1);
    }

    // -- globs -------------------------------------------------------------

    #[test]
    fn a_star_spans_one_segment_and_a_double_star_spans_any() {
        assert!(path_matches(
            "crates/*/src/lib.rs",
            "crates/broker/src/lib.rs"
        ));
        assert!(!path_matches("crates/*/lib.rs", "crates/broker/src/lib.rs"));
        assert!(path_matches("crates/**/lib.rs", "crates/broker/src/lib.rs"));
        assert!(path_matches("crates/**", "crates/broker/src/lib.rs"));
        // `**` matching nothing is what makes `a/**/b` cover `a/b`.
        assert!(path_matches("crates/**/lib.rs", "crates/lib.rs"));
        assert!(!path_matches("crates/**", "packages/broker.rs"));
    }

    // -- conflicts ---------------------------------------------------------

    #[test]
    fn a_declared_area_whose_paths_are_absent_is_reported() {
        let mut area_paths = BTreeMap::new();
        area_paths.insert("frontend".to_string(), vec!["web/**".to_string()]);

        let mut change = facts(&["crates/broker/src/lib.rs"]);
        change.classification.areas.insert("frontend".to_string());
        let conflicts = classification_conflicts(&change, &area_paths);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].declared_area, "frontend");

        // An area the repository never described is not second-guessed.
        change.classification.areas.clear();
        change.classification.areas.insert("infra".to_string());
        assert!(classification_conflicts(&change, &area_paths).is_empty());
    }

    // -- scheduling --------------------------------------------------------

    fn one(review_type: &str) -> Vec<EligibleReview> {
        vec![EligibleReview {
            review_type: review_type.to_string(),
            because: vec!["rule".to_string()],
            excluded: None,
            undetermined: None,
        }]
    }

    // -- freshness (#172) --------------------------------------------------

    /// One dimension's settled review, bound to `head` on base `base`.
    fn settled(
        review_type: &str,
        head: &str,
        base: Option<&str>,
    ) -> BTreeMap<ReviewType, ReviewSpend> {
        let mut spend = BTreeMap::new();
        spend.insert(
            review_type.to_string(),
            ReviewSpend {
                requested_count: 1,
                last_requested_ms: Some(0),
                last_requested_commit: Some(head.to_string()),
                last_requested_base: base.map(str::to_string),
            },
        );
        spend
    }

    /// `freshness` on one dimension, everything else left at its default.
    fn with_freshness(review_type: &str, freshness: ReviewFreshness) -> ReviewTriggerPolicy {
        let mut policy = enabled(Vec::new());
        policy.schedule.insert(
            review_type.to_string(),
            ReviewSchedule {
                freshness,
                ..Default::default()
            },
        );
        policy
    }

    /// The default, and the regression that matters most: a repository that
    /// never writes `freshness` must not notice this feature exists.
    #[test]
    fn a_moving_base_does_not_invalidate_by_default() {
        let policy = enabled(Vec::new());
        let spend = settled("code", "head1", Some("base1"));
        let decisions = schedule(
            &policy,
            &one("code"),
            &spend,
            "head1",
            Some("base2"),
            10_000_000,
        );
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
    }

    #[test]
    fn a_moving_base_invalidates_a_head_and_base_dimension() {
        let policy = with_freshness("code", ReviewFreshness::HeadAndBase);
        let spend = settled("code", "head1", Some("base1"));
        let decisions = schedule(
            &policy,
            &one("code"),
            &spend,
            "head1",
            Some("base2"),
            10_000_000,
        );
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Request { .. }),
            "{decisions:?}"
        );
    }

    #[test]
    fn a_still_base_leaves_a_head_and_base_dimension_settled() {
        let policy = with_freshness("code", ReviewFreshness::HeadAndBase);
        let spend = settled("code", "head1", Some("base1"));
        let decisions = schedule(
            &policy,
            &one("code"),
            &spend,
            "head1",
            Some("base1"),
            10_000_000,
        );
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
    }

    /// The whole point of #172: the strict rule is declared per dimension, so
    /// `security` stays valid on the exact head it was reviewed at while
    /// `code` re-reviews. One rule for both is what forced the blanket
    /// override that waived security along with code.
    #[test]
    fn freshness_is_declared_per_dimension() {
        let mut policy = with_freshness("code", ReviewFreshness::HeadAndBase);
        policy.schedule.insert(
            "security".to_string(),
            ReviewSchedule {
                freshness: ReviewFreshness::Head,
                ..Default::default()
            },
        );
        let eligible = vec![
            EligibleReview {
                review_type: "code".to_string(),
                because: vec!["rule".to_string()],
                excluded: None,
                undetermined: None,
            },
            EligibleReview {
                review_type: "security".to_string(),
                because: vec!["rule".to_string()],
                excluded: None,
                undetermined: None,
            },
        ];
        let mut spend = settled("code", "head1", Some("base1"));
        spend.extend(settled("security", "head1", Some("base1")));
        let decisions = schedule(
            &policy,
            &eligible,
            &spend,
            "head1",
            Some("base2"),
            10_000_000,
        );
        let by_type: BTreeMap<&str, &ReviewTriggerDecision> = decisions
            .iter()
            .map(|decision| (decision.review_type(), decision))
            .collect();
        assert!(
            matches!(by_type["code"], ReviewTriggerDecision::Request { .. }),
            "{decisions:?}"
        );
        assert!(
            matches!(by_type["security"], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
    }

    /// A base nobody recorded is not a base nobody moved. The ledger predates
    /// `base_commit`, so the row says nothing; re-reviewing costs one review,
    /// and the other reading passes a review that may well be stale.
    #[test]
    fn a_base_that_cannot_be_compared_counts_as_moved() {
        let policy = with_freshness("code", ReviewFreshness::HeadAndBase);
        let unrecorded = settled("code", "head1", None);
        assert!(
            matches!(
                schedule(
                    &policy,
                    &one("code"),
                    &unrecorded,
                    "head1",
                    Some("base1"),
                    10_000_000
                )[0],
                ReviewTriggerDecision::Request { .. }
            ),
            "a row with no recorded base must re-review"
        );
        let uncallable = settled("code", "head1", Some("base1"));
        assert!(
            matches!(
                schedule(
                    &policy,
                    &one("code"),
                    &uncallable,
                    "head1",
                    None,
                    10_000_000
                )[0],
                ReviewTriggerDecision::Request { .. }
            ),
            "a caller that cannot name today's base must re-review"
        );
    }

    /// `always_on_new_head` says new *head*. Letting a moved base lift the cap
    /// would turn a `head_and_base` dimension on a busy trunk into one review
    /// per merge into the base branch, with no ceiling at all.
    #[test]
    fn a_moved_base_does_not_lift_the_per_pull_request_cap() {
        let mut policy = with_freshness("code", ReviewFreshness::HeadAndBase);
        policy.schedule.insert(
            "code".to_string(),
            ReviewSchedule {
                freshness: ReviewFreshness::HeadAndBase,
                max_per_pull_request: 2,
                always_on_new_head: true,
                ..Default::default()
            },
        );
        let mut spend = settled("code", "head1", Some("base1"));
        spend.get_mut("code").unwrap().requested_count = 2;
        let decisions = schedule(
            &policy,
            &one("code"),
            &spend,
            "head1",
            Some("base2"),
            10_000_000,
        );
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
        // The same exhausted budget still re-reviews on a genuinely new head,
        // which is what `always_on_new_head` was asked for.
        let on_new_head = schedule(
            &policy,
            &one("code"),
            &spend,
            "head2",
            Some("base2"),
            10_000_000,
        );
        assert!(
            matches!(on_new_head[0], ReviewTriggerDecision::Request { .. }),
            "{on_new_head:?}"
        );
    }

    #[test]
    fn a_first_review_is_requested() {
        let policy = enabled(Vec::new());
        let decisions = schedule(
            &policy,
            &one("code"),
            &BTreeMap::new(),
            "abc123",
            None,
            1_000,
        );
        assert!(matches!(
            decisions[0],
            ReviewTriggerDecision::Request { .. }
        ));
    }

    #[test]
    fn a_review_already_bound_to_this_head_is_skipped_not_deferred() {
        // Settled, not postponed: no later tick on this same commit will make
        // spending another review worthwhile.
        let policy = enabled(Vec::new());
        let mut spend = BTreeMap::new();
        spend.insert(
            "code".to_string(),
            ReviewSpend {
                requested_count: 1,
                last_requested_ms: Some(0),
                last_requested_commit: Some("abc123".to_string()),
                last_requested_base: None,
            },
        );
        let decisions = schedule(&policy, &one("code"), &spend, "abc123", None, 10_000_000);
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
    }

    #[test]
    fn a_new_head_inside_the_debounce_window_defers_with_a_retry_time() {
        let policy = enabled(Vec::new());
        let mut spend = BTreeMap::new();
        spend.insert(
            "code".to_string(),
            ReviewSpend {
                requested_count: 1,
                last_requested_ms: Some(1_000),
                last_requested_commit: Some("old".to_string()),
                last_requested_base: None,
            },
        );
        // Default debounce is 600s; 60s have passed.
        let decisions = schedule(&policy, &one("code"), &spend, "new", None, 61_000);
        match &decisions[0] {
            ReviewTriggerDecision::Defer { retry_after_ms, .. } => {
                assert_eq!(*retry_after_ms, Some(601_000));
            }
            other => panic!("expected Defer, got {other:?}"),
        }
    }

    #[test]
    fn past_the_debounce_window_the_same_facts_request() {
        let policy = enabled(Vec::new());
        let mut spend = BTreeMap::new();
        spend.insert(
            "code".to_string(),
            ReviewSpend {
                requested_count: 1,
                last_requested_ms: Some(1_000),
                last_requested_commit: Some("old".to_string()),
                last_requested_base: None,
            },
        );
        let decisions = schedule(&policy, &one("code"), &spend, "new", None, 601_001);
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Request { .. }),
            "{decisions:?}"
        );
    }

    #[test]
    fn the_per_pull_request_cap_skips_once_it_is_reached() {
        let policy = enabled(Vec::new());
        let mut spend = BTreeMap::new();
        spend.insert(
            "code".to_string(),
            ReviewSpend {
                requested_count: 8,
                last_requested_ms: Some(0),
                last_requested_commit: Some("old".to_string()),
                last_requested_base: None,
            },
        );
        let decisions = schedule(&policy, &one("code"), &spend, "new", None, 10_000_000);
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Skip { .. }),
            "{decisions:?}"
        );
    }

    #[test]
    fn always_on_new_head_overrides_the_cap_but_not_the_debounce() {
        let mut policy = enabled(Vec::new());
        policy.schedule.insert(
            "code".to_string(),
            ReviewSchedule {
                debounce_seconds: 600,
                max_per_pull_request: 1,
                always_on_new_head: true,
                freshness: ReviewFreshness::Head,
            },
        );
        let mut spend = BTreeMap::new();
        spend.insert(
            "code".to_string(),
            ReviewSpend {
                requested_count: 9,
                last_requested_ms: Some(0),
                last_requested_commit: Some("old".to_string()),
                last_requested_base: None,
            },
        );
        assert!(matches!(
            schedule(&policy, &one("code"), &spend, "new", None, 10_000_000)[0],
            ReviewTriggerDecision::Request { .. }
        ));
        // Still debounced, because the cap and the rate limit bound different
        // things: total spend versus burst.
        assert!(matches!(
            schedule(&policy, &one("code"), &spend, "new", None, 1_000)[0],
            ReviewTriggerDecision::Defer { .. }
        ));
    }

    #[test]
    fn each_type_carries_its_own_schedule() {
        let mut policy = enabled(Vec::new());
        policy.schedule.insert(
            "security".to_string(),
            ReviewSchedule {
                debounce_seconds: 0,
                max_per_pull_request: 0,
                always_on_new_head: false,
                freshness: ReviewFreshness::Head,
            },
        );
        let eligible = vec![
            EligibleReview {
                review_type: "code".to_string(),
                because: vec!["r".to_string()],
                excluded: None,
                undetermined: None,
            },
            EligibleReview {
                review_type: "security".to_string(),
                because: vec!["r".to_string()],
                excluded: None,
                undetermined: None,
            },
        ];
        let mut spend = BTreeMap::new();
        for review_type in ["code", "security"] {
            spend.insert(
                review_type.to_string(),
                ReviewSpend {
                    requested_count: 2,
                    last_requested_ms: Some(0),
                    last_requested_commit: Some("old".to_string()),
                    last_requested_base: None,
                },
            );
        }
        let decisions = schedule(&policy, &eligible, &spend, "new", None, 1_000);
        assert!(
            matches!(decisions[0], ReviewTriggerDecision::Defer { .. }),
            "{decisions:?}"
        );
        assert!(
            matches!(decisions[1], ReviewTriggerDecision::Request { .. }),
            "{decisions:?}"
        );
    }

    // -- policy loading ----------------------------------------------------

    fn write_config(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".aethyme")).unwrap();
        std::fs::write(dir.join(".aethyme/config.toml"), body).unwrap();
    }

    #[test]
    fn a_missing_file_or_table_loads_the_disabled_default() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!ReviewTriggerPolicy::load(temp.path()).unwrap().enabled);
        write_config(temp.path(), "[review]\nenabled = true\n");
        assert!(!ReviewTriggerPolicy::load(temp.path()).unwrap().enabled);
    }

    #[test]
    fn a_policy_round_trips_from_toml() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            r#"
[review.trigger]
enabled = true

[[review.trigger.rule]]
name = "auth"
require = ["security"]
paths = ["src/auth/**"]
on = ["pull_request_opened", "replacement_commit"]

[review.trigger.schedule.security]
debounce_seconds = 60
max_per_pull_request = 3
always_on_new_head = true
"#,
        );
        let policy = ReviewTriggerPolicy::load(temp.path()).unwrap();
        assert!(policy.enabled);
        assert_eq!(
            policy.rule[0].on,
            vec![
                ReviewTrigger::PullRequestOpened,
                ReviewTrigger::ReplacementCommit
            ]
        );
        assert_eq!(policy.schedule_for("security").debounce_seconds, 60);
        // An unlisted type falls back rather than inheriting security's.
        assert_eq!(policy.schedule_for("code"), &ReviewSchedule::default());
    }

    #[test]
    fn a_newer_schema_refuses_rather_than_reviewing_nothing() {
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.trigger]\nschema_version = 99\nenabled = true\n",
        );
        assert!(matches!(
            ReviewTriggerPolicy::load(temp.path()),
            Err(ReviewTriggerError::UnsupportedSchema { found: 99, .. })
        ));
    }

    #[test]
    fn a_rule_that_requires_nothing_is_rejected() {
        // A rule that matches but requires nothing is a rule that silently does
        // nothing -- indistinguishable, once running, from a policy that was
        // never loaded. Refuse it at load, where an operator is still looking.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.trigger]\nenabled = true\n\n\
             [[review.trigger.rule]]\nname = \"empty\"\nrequire = []\n",
        );
        assert!(matches!(
            ReviewTriggerPolicy::load(temp.path()),
            Err(ReviewTriggerError::RuleRequiresNothing { index: 0, .. })
        ));
    }

    #[test]
    fn a_rule_that_omits_require_entirely_is_rejected_too() {
        // `require` defaults to empty since a rule may instead `waive` or add
        // `labels` (#584), so `validate` is what refuses a rule that does
        // nothing. Pinned so a missing field can never become a no-op rule.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\nname = \"empty\"\n",
        );
        assert!(matches!(
            ReviewTriggerPolicy::load(temp.path()),
            Err(ReviewTriggerError::RuleRequiresNothing { index: 0, .. })
        ));
    }

    #[test]
    fn a_misspelled_field_is_rejected_rather_than_ignored() {
        // `deny_unknown_fields` is the difference between a typo that costs a
        // review and a typo that fails loudly at load.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            "[review.trigger]\nenabled = true\n\n[[review.trigger.rule]]\n\
             require = [\"code\"]\npath = [\"src/**\"]\n",
        );
        assert!(matches!(
            ReviewTriggerPolicy::load(temp.path()),
            Err(ReviewTriggerError::Parse { .. })
        ));
    }

    #[test]
    fn a_rule_waiting_for_a_transition_no_tick_reports_is_rejected() {
        // `merge_queue_entered` parses, reads sensibly, and can never fire:
        // nothing the tick can ask the provider distinguishes it. Accepting it
        // would reproduce the exact bug this trigger vocabulary was written to
        // fix -- configuration that looks active and is dead.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            r#"[review.trigger]
enabled = true

[[review.trigger.rule]]
name = "queued"
require = ["code"]
on = ["merge_queue_entered"]
"#,
        );
        assert!(matches!(
            ReviewTriggerPolicy::load(temp.path()),
            Err(ReviewTriggerError::RuleWaitsForever {
                index: 0,
                trigger: "merge_queue_entered",
                ..
            })
        ));
    }

    #[test]
    fn every_other_transition_is_still_accepted_in_a_rule() {
        // The guard above rejects by name, so it must not drift into rejecting
        // the nine triggers a tick genuinely derives.
        let temp = tempfile::tempdir().unwrap();
        write_config(
            temp.path(),
            r#"[review.trigger]
enabled = true

[[review.trigger.rule]]
name = "everything"
require = ["code"]
on = [
    "pull_request_opened",
    "additional_commit",
    "replacement_commit",
    "ready_for_review",
    "reopened",
    "base_retargeted",
    "review_dismissed",
    "scheduled",
    "manual",
]
"#,
        );
        let policy = ReviewTriggerPolicy::load(temp.path()).unwrap();
        assert_eq!(policy.rule[0].on.len(), 9);
    }

    #[test]
    fn unsolicited_is_a_ledger_trigger_but_not_a_policy_trigger() {
        assert_eq!(
            ReviewTrigger::parse("unsolicited"),
            Some(ReviewTrigger::Unsolicited)
        );
        assert_eq!(ReviewTrigger::Unsolicited.as_str(), "unsolicited");
        assert!(!ReviewTrigger::Unsolicited.is_observable());
    }
}
