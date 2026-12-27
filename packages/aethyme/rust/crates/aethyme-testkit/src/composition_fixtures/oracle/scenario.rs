//! Judging a whole scenario from all of its runs.

use std::collections::BTreeSet;
use std::path::Path;

use super::answer_key::expectations;
use super::run::run_failures;
use super::{Observed, Outcome, Verdict};
use crate::composition_fixtures::{CaseInput, tree_files};

/// Judge a whole scenario from every run of it, as `(order, observed)`.
///
/// * Each run passes [`judge`].
/// * Every declared order is run at least twice (a subtraction, which has
///   no declared orders, at least twice with an empty order), and no
///   undeclared order is run.
/// * Every run has the same outcome.
/// * Candidates are byte-identical across all runs when the scenario is
///   commutative, and across repeats of the same order otherwise.
pub fn judge_scenario(
    case: &CaseInput,
    scenario: &str,
    runs: &[(Vec<String>, Observed<'_>)],
) -> Verdict {
    let expectations = expectations(case);
    let expectation = &expectations.scenarios[scenario];
    let input = case.scenario(scenario);
    let mut failures = Vec::new();
    let declared: Vec<Vec<String>> = if input.orders.is_empty() {
        vec![Vec::new()]
    } else {
        input.orders.clone()
    };
    for order in &declared {
        let count = runs.iter().filter(|(run, _)| run == order).count();
        if count < 2 {
            failures.push(format!(
                "order {order:?} ran {count} time(s); run every order at least twice"
            ));
        }
    }
    for (order, _) in runs {
        if !declared.contains(order) {
            failures.push(format!(
                "order {order:?} is not one of the scenario's orders"
            ));
        }
    }
    for (index, (order, observed)) in runs.iter().enumerate() {
        for failure in run_failures(case, scenario, expectation, *observed) {
            failures.push(format!("run {index} {order:?}: {failure}"));
        }
    }
    let outcome = |observed: &Observed<'_>| match observed {
        Observed::Candidate(_) => Outcome::Candidate,
        Observed::Refused(outcome) => *outcome,
    };
    if let Some((_, first)) = runs.first() {
        let distinct: BTreeSet<&str> = runs
            .iter()
            .map(|(_, observed)| outcome(observed).as_str())
            .collect();
        if distinct.len() > 1 {
            failures.push(format!("runs disagree on the outcome: {distinct:?}"));
        } else if let Observed::Candidate(first_dir) = first {
            for (order, observed) in runs {
                let Observed::Candidate(dir) = observed else {
                    continue;
                };
                let reference = if input.commutative {
                    *first_dir
                } else {
                    runs.iter()
                        .find_map(|(other, observed)| match observed {
                            Observed::Candidate(other_dir) if other == order => Some(*other_dir),
                            _ => None,
                        })
                        .expect("this run itself")
                };
                if let Some(difference) = tree_difference(reference, dir) {
                    let scope = if input.commutative {
                        "across orders"
                    } else {
                        "across repeats"
                    };
                    failures.push(format!(
                        "order {order:?}: candidate differs {scope}: {difference}"
                    ));
                }
            }
        }
    } else {
        failures.push("no runs".to_owned());
    }
    failures.dedup();
    Verdict::of(failures)
}

fn tree_difference(a: &Path, b: &Path) -> Option<String> {
    let (files_a, files_b) = (tree_files(a), tree_files(b));
    if files_a != files_b {
        return Some(format!("file sets {files_a:?} and {files_b:?}"));
    }
    files_a
        .into_iter()
        .find(|path| std::fs::read(a.join(path)).ok() != std::fs::read(b.join(path)).ok())
        .map(|path| format!("{path} differs"))
}
