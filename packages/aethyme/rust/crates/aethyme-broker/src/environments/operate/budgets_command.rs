//! The budgets command.

use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::cli::{Failure, Options, Output, check, environment_failure, workspace};
use crate::environments::store::EnvironmentStore;
use crate::exit_status;
use serde_json::json;

pub(in crate::environments) fn run_budgets(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let checked = check(&workspace)?;
    let Some(file) = checked
        .file
        .as_ref()
        .filter(|_| checked.diagnostics.is_empty())
    else {
        return Err(Failure {
            code: "invalid_environments_file",
            message: format!("{ENVIRONMENTS_FILE} has validation problems"),
            next_action: "run `aethyme env validate` and fix every problem".into(),
            exit: exit_status::VERIFICATION_FAILED,
        });
    };
    let repository = crate::gates::git_origin_fingerprint(&workspace.repo);
    let (timings, footprints) = match EnvironmentStore::open_default_read_only()
        .map_err(|error| environment_failure(error.to_string()))?
    {
        Some(store) => (
            store
                .timings(&repository)
                .map_err(|error| environment_failure(error.to_string()))?,
            store
                .footprints(&repository)
                .map_err(|error| environment_failure(error.to_string()))?,
        ),
        None => Default::default(),
    };
    let metrics = super::super::budgets::report(&file.budgets, &timings, &footprints);
    let mut text = String::new();
    if metrics.is_empty() {
        text.push_str("no budgets declared and nothing recorded yet\n");
    }
    let number = |value: Option<f64>| value.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
    for metric in &metrics {
        text.push_str(&format!(
            "  {:<28} {:<9} n={:<4} p50 {:>8} p95 {:>8} budget {:>6} {}{}\n",
            metric.metric,
            metric.status,
            metric.count,
            number(metric.p50),
            number(metric.p95),
            metric
                .budget
                .map_or_else(|| "-".to_string(), |b| b.to_string()),
            if metric.unit == "seconds" { "s" } else { "MiB" },
            metric
                .trend
                .as_ref()
                .map(|t| format!("  trend {:+.1}%", t.change_pct))
                .unwrap_or_default(),
        ));
        if metric.failures > 0 {
            text.push_str(&format!(
                "      {} failed run(s) kept apart\n",
                metric.failures
            ));
        }
    }
    let mut value = json!({
        "schema": super::super::cli::BUDGETS_SCHEMA,
        "repository": repository,
        "metrics": metrics,
    });
    if options.act {
        let mut store = EnvironmentStore::open_default()
            .map_err(|error| environment_failure(error.to_string()))?;
        let outcomes =
            super::super::budget_outcomes::act_for_repository(&workspace.worktree_root, &mut store)
                .map_err(environment_failure)?
                .ok_or_else(|| Failure {
                    code: "outcomes_not_enabled",
                    message: format!("{ENVIRONMENTS_FILE} has no [budgets.outcomes], or the default branch declares no [[automation.outcomes]] source = \"{}\" rule and issue = true is not set", super::super::budget_outcomes::BUDGET_OUTCOME_SOURCE),
                    next_action: format!("add [budgets.outcomes] here, declare [[automation.outcomes]] source = \"{}\" in .aethyme/config.toml on the default branch, and allow [automation] issues", super::super::budget_outcomes::BUDGET_OUTCOME_SOURCE),
                    exit: exit_status::REFUSED,
                })?;
        text.push_str(&format!(
            "outcomes: {} metric(s) had a new window\n",
            outcomes.windows
        ));
        for action in &outcomes.actions {
            text.push_str(&format!(
                "  {:?} {} ({}): {} {}\n",
                action.action.kind,
                action.action.metric,
                action.action.reason,
                action.status,
                action.detail
            ));
        }
        value["outcomes"] = serde_json::to_value(&outcomes)
            .map_err(|error| environment_failure(error.to_string()))?;
    }
    Ok((value, text, exit_status::SUCCESS))
}
