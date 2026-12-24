//! The prebuild command.

use super::open;
use crate::environments::cli::{Failure, Options, Output, environment_failure, workspace};
use crate::environments::store::EnvironmentStore;
use crate::exit_status;
use serde_json::json;

/// `env budgets` (#1239): declared budgets against recorded timings and
/// measured footprints. Read-only; a host with no store reports no data.
/// `env prebuild [--run [--name <n>]]` (#1237).
pub(in crate::environments) fn run_prebuild(options: &Options) -> Result<Output, Failure> {
    let workspace = workspace(options)?;
    let main_root = workspace
        .repo
        .main_root()
        .map_err(|error| environment_failure(error.to_string()))?;
    if options.run {
        let host = super::super::prebuild::host_file().map_err(environment_failure)?;
        let (mut lifecycle, _) = open("env prebuild", false)?;
        let mut reporter = super::super::prebuild::RepositoryReporter {
            main_root: &main_root,
        };
        let reports = super::super::prebuild::run_for_repository(
            &mut lifecycle,
            &main_root,
            &host,
            true,
            options.name.as_deref(),
            &mut reporter,
        )
        .map_err(environment_failure)?;
        let mut text = String::new();
        if reports.is_empty() {
            text.push_str("the default branch declares no [[prebuild]] entries\n");
        }
        for report in &reports {
            text.push_str(&format!(
                "  {:<20} {:<10} {}{}\n",
                report.name,
                report.result,
                report
                    .digest
                    .as_deref()
                    .map(|d| &d[..12.min(d.len())])
                    .unwrap_or("-"),
                report
                    .detail
                    .as_deref()
                    .map(|d| format!("  {d}"))
                    .unwrap_or_default()
            ));
        }
        let failed = reports
            .iter()
            .any(|r| matches!(r.result, "failed" | "error"));
        let value = json!({
            "schema": super::super::prebuild::PREBUILD_SCHEMA,
            "prebuilds": reports,
        });
        let exit = if failed {
            exit_status::FAILED
        } else if reports.iter().any(|r| r.result == "not_approved") {
            exit_status::REFUSED
        } else {
            exit_status::SUCCESS
        };
        return Ok((value, text, exit));
    }
    let declared = super::super::shared::declared_file(&main_root)
        .map_err(environment_failure)?
        .map(|file| file.prebuild)
        .unwrap_or_default();
    let repository = crate::gates::git_origin_fingerprint(&workspace.repo);
    let states: std::collections::BTreeMap<String, super::super::prebuild::PrebuildState> =
        match EnvironmentStore::open_default_read_only()
            .map_err(|error| environment_failure(error.to_string()))?
        {
            Some(store) => store
                .prebuild_states()
                .map_err(|error| environment_failure(error.to_string()))?
                .into_iter()
                .filter(|(repo, ..)| *repo == repository)
                .map(|(_, name, _, state)| (name, serde_json::from_str(&state).unwrap_or_default()))
                .collect(),
            None => Default::default(),
        };
    let mut text = String::new();
    if declared.is_empty() {
        text.push_str("the default branch declares no [[prebuild]] entries\n");
    }
    let mut entries = Vec::new();
    for spec in &declared {
        let state = states.get(&spec.name).cloned().unwrap_or_default();
        let last = state.runs.last();
        text.push_str(&format!(
            "  {:<20} {:<8} {} @ {}{}{}\n",
            spec.name,
            serde_json::to_value(state.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            spec.reference,
            state
                .commit
                .as_deref()
                .map(|c| &c[..12.min(c.len())])
                .unwrap_or("-"),
            last.map(|run| format!(
                "  last build {} in {:.0}s{}",
                if run.ok { "ok" } else { "failed" },
                run.seconds,
                run.derived_from
                    .as_deref()
                    .map(|id| format!(" from {id}"))
                    .unwrap_or_default()
            ))
            .unwrap_or_default(),
            state
                .reason
                .as_deref()
                .map(|r| format!("  ({r})"))
                .unwrap_or_default()
        ));
        entries.push(json!({
            "name": spec.name,
            "ref": spec.reference,
            "profile": spec.profile,
            "component": spec.component,
            "when": spec.when,
            "state": state,
        }));
    }
    Ok((
        json!({
            "schema": super::super::prebuild::PREBUILD_SCHEMA,
            "prebuilds": entries,
        }),
        text,
        exit_status::SUCCESS,
    ))
}
