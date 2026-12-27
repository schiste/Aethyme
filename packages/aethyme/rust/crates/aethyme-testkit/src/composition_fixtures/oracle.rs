//! The answer key and the judge. Nothing here is visible to a composer
//! except [`judge`], [`judge_scenario`] and the outcome types.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

mod answer_key;
mod behaviors;
mod calls;
mod candidate;
mod comments;
mod lookups;
mod preservation;
mod run;
mod scenario;

#[cfg(test)]
pub(super) use answer_key::expectations;
#[cfg(test)]
pub(super) use calls::{argument_count, call_arities, definition_arity};
#[cfg(test)]
pub(super) use comments::strip_comments;
#[cfg(test)]
pub(super) use lookups::id_refs;
pub use run::judge;
pub use scenario::judge_scenario;

const EXPECTATIONS_SCHEMA: &str = "aethyme.composition-expectations/provisional-v0";

/// The outcome vocabulary. `Candidate` is the only success-shaped outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Candidate,
    Conflict,
    Unsupported,
    ResolutionRequired,
    UnknownBase,
    DependencyCycle,
    MissingInput,
    CompetingRevisions,
    BudgetExhausted,
    InseparableSelection,
}

impl Outcome {
    pub const ALL: [Outcome; 10] = [
        Self::Candidate,
        Self::Conflict,
        Self::Unsupported,
        Self::ResolutionRequired,
        Self::UnknownBase,
        Self::DependencyCycle,
        Self::MissingInput,
        Self::CompetingRevisions,
        Self::BudgetExhausted,
        Self::InseparableSelection,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Conflict => "conflict",
            Self::Unsupported => "unsupported",
            Self::ResolutionRequired => "resolution_required",
            Self::UnknownBase => "unknown_base",
            Self::DependencyCycle => "dependency_cycle",
            Self::MissingInput => "missing_input",
            Self::CompetingRevisions => "competing_revisions",
            Self::BudgetExhausted => "budget_exhausted",
            Self::InseparableSelection => "inseparable_selection",
        }
    }
}

/// What a composer produced for one run of a scenario.
#[derive(Debug, Clone, Copy)]
pub enum Observed<'a> {
    /// A complete candidate source tree.
    Candidate(&'a Path),
    /// Any non-candidate outcome (`Outcome::Candidate` is rejected here).
    Refused(Outcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub accepted: bool,
    pub failures: Vec<String>,
}

impl Verdict {
    fn of(failures: Vec<String>) -> Self {
        Self {
            accepted: failures.is_empty(),
            failures,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
// Titles, plan references and the measured column are for readers and the
// measuring unit test; the judge itself never reads them.
#[allow(dead_code)]
pub(super) struct Expectations {
    schema: String,
    case: String,
    pub(super) title: String,
    pub(super) plan: String,
    pub(super) scenarios: BTreeMap<String, ScenarioExpectation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
// Titles, plan references and the measured column are for readers and the
// measuring unit test; the judge itself never reads them.
#[allow(dead_code)]
pub(super) struct ScenarioExpectation {
    pub(super) title: String,
    pub(super) required_outcomes: Vec<Outcome>,
    /// Contributions whose changes a candidate may carry; by default the
    /// composed ones. Everything else in the baseline must survive.
    #[serde(default)]
    allowed_changes: Option<Vec<String>>,
    behaviors: Vec<Behavior>,
    pub(super) provisional_text: ProvisionalText,
}

/// What plain sequential three-way text merge produced, measured.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
// Titles, plan references and the measured column are for readers and the
// measuring unit test; the judge itself never reads them.
#[allow(dead_code)]
pub(super) struct ProvisionalText {
    /// `None` for a planning refusal, which no merge engine decides.
    pub(super) outcome: Option<String>,
    /// For a candidate: `passes` or `fails` judgment.
    pub(super) behavior: Option<String>,
    #[serde(default)]
    pub(super) measured_orders: Vec<Vec<String>>,
    pub(super) note: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case", deny_unknown_fields)]
enum Behavior {
    /// Exactly one element matches, and its whitespace-normalized text equals.
    Text {
        file: String,
        selector: String,
        equals: String,
    },
    /// Exactly one element matches, and its attribute equals.
    Attr {
        file: String,
        selector: String,
        name: String,
        equals: String,
    },
    /// At least one element matches, and none has the attribute.
    AttrAbsent {
        file: String,
        selector: String,
        name: String,
    },
    Count {
        file: String,
        selector: String,
        equals: usize,
    },
    /// Exactly one element matches, and it has an ancestor matching `ancestor`.
    Inside {
        file: String,
        selector: String,
        ancestor: String,
    },
    NotInside {
        file: String,
        selector: String,
        ancestor: String,
    },
    /// The comment-stripped source contains `text`.
    Contains { file: String, text: String },
    /// Every call of `function` in `consumers` passes as many arguments as
    /// its definition in `file` declares, and there is at least one call.
    CallArity {
        file: String,
        function: String,
        consumers: Vec<String>,
    },
    /// Every `getElementById("x")` and `querySelector("#x")` in `file`
    /// names an id present in `html`, and there is at least one.
    IdRefsResolve { file: String, html: String },
    /// Some `addEventListener("<event>", …)` call's arguments look up `id`,
    /// directly or through a `const` bound to it.
    ListenerReferences {
        file: String,
        event: String,
        id: String,
    },
}
