//! Judging one run of a scenario.

use super::answer_key::{allowed, expectations};
use super::candidate::candidate_failures;
use super::preservation::preservation_failures;
use super::{Observed, Outcome, ScenarioExpectation, Verdict};
use crate::composition_fixtures::CaseInput;

/// Judge one run: the outcome must be one the plan accepts and, for a
/// candidate, every generic check and stated behavior must hold.
pub fn judge(case: &CaseInput, scenario: &str, observed: Observed<'_>) -> Verdict {
    let expectations = expectations(case);
    let expectation = &expectations.scenarios[scenario];
    Verdict::of(run_failures(case, scenario, expectation, observed))
}

pub(super) fn run_failures(
    case: &CaseInput,
    scenario: &str,
    expectation: &ScenarioExpectation,
    observed: Observed<'_>,
) -> Vec<String> {
    let outcome = match observed {
        Observed::Candidate(_) => Outcome::Candidate,
        Observed::Refused(outcome) => outcome,
    };
    if outcome == Outcome::Candidate && matches!(observed, Observed::Refused(_)) {
        return vec!["a refusal cannot carry the candidate outcome".to_owned()];
    }
    if !expectation.required_outcomes.contains(&outcome) {
        let names: Vec<&str> = expectation
            .required_outcomes
            .iter()
            .map(|outcome| outcome.as_str())
            .collect();
        return vec![format!(
            "outcome {} is not one of {names:?}",
            outcome.as_str()
        )];
    }
    let Observed::Candidate(dir) = observed else {
        return Vec::new();
    };
    let mut failures = candidate_failures(dir);
    failures.extend(preservation_failures(
        case,
        scenario,
        &allowed(case, scenario, expectation),
        dir,
    ));
    for behavior in &expectation.behaviors {
        if let Err(failure) = behavior.check(dir) {
            failures.push(failure);
        }
    }
    failures
}
