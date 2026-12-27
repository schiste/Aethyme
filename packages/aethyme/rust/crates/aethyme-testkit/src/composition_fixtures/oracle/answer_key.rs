//! Loading a case's expectations and checking they are coherent.

use std::collections::BTreeSet;

use super::{EXPECTATIONS_SCHEMA, Expectations, Outcome, ScenarioExpectation};
use crate::composition_fixtures::{CaseInput, fixtures_root};

pub(in crate::composition_fixtures) fn expectations(case: &CaseInput) -> Expectations {
    let path = fixtures_root()
        .join("expectations")
        .join(&case.kind)
        .join(format!("{}.json", case.case));
    let parsed: Expectations = serde_json::from_str(&crate::repos::read(&path))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert_eq!(parsed.schema, EXPECTATIONS_SCHEMA, "{}", path.display());
    assert_eq!(parsed.case, case.case, "{}", path.display());
    let ids: BTreeSet<&String> = case.scenarios.iter().map(|scenario| &scenario.id).collect();
    assert_eq!(
        ids,
        parsed.scenarios.keys().collect(),
        "{}: scenario ids",
        path.display()
    );
    for (id, scenario) in &parsed.scenarios {
        assert!(
            !scenario.required_outcomes.is_empty(),
            "{}/{id}: no outcome",
            case.case
        );
        assert_eq!(
            scenario.required_outcomes.contains(&Outcome::Candidate),
            !scenario.behaviors.is_empty(),
            "{}/{id}: a scenario accepts a candidate exactly when it states behaviors",
            case.case
        );
        if scenario.required_outcomes.contains(&Outcome::Candidate) {
            assert!(
                !allowed(case, id, scenario).is_empty(),
                "{}/{id}: no allowed changes",
                case.case
            );
        }
    }
    parsed
}

pub(super) fn allowed(
    case: &CaseInput,
    scenario: &str,
    expectation: &ScenarioExpectation,
) -> Vec<String> {
    let mut ids = expectation
        .allowed_changes
        .clone()
        .unwrap_or_else(|| case.scenario(scenario).request.compose.clone());
    ids.sort();
    ids.dedup();
    ids
}
