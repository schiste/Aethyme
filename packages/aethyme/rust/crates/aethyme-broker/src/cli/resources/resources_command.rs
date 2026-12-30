//! `broker resources`.

use super::*;

mod acquire;
mod costs;
mod list;
mod measure;
mod memory;
mod plan;
mod pressure;
mod reap;
mod reconcile;
mod renew;
mod request;
mod run;
mod run_report;

use acquire::acquire_request;
use costs::resources_costs;
use list::resources_list;
use measure::resources_measure;
use memory::resources_memory;
use plan::{explain_request, plan_request};
use pressure::resources_pressure;
use reap::{preview_reap, reap_dead_holders};
use reconcile::resources_reconcile;
use renew::resources_renew_release;
use request::resources_request;
use run::resources_run;
use run_report::{finish_run, run_failure};

pub(in super::super) fn run_resources(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message(
            "resources requires plan, explain, costs, measure, memory, pressure, acquire, run, artifact-run, renew, release, list, or reconcile"
                .into(),
        )
        })?;
    match action {
        "costs" => resources_costs(&parsed)?,
        "measure" => resources_measure(&parsed)?,
        "memory" => resources_memory(&parsed)?,
        "__memory-guard" => crate::memory_guard::watch(),
        "pressure" => resources_pressure(&parsed)?,
        "plan" | "explain" | "acquire" => resources_request(&parsed, action)?,
        "renew" | "release" => resources_renew_release(&parsed, action)?,
        "run" | "artifact-run" => resources_run(&parsed, action)?,
        "list" => resources_list(&parsed)?,
        "reap" if parsed.dry_run => preview_reap(&parsed)?,
        "reap" => reap_dead_holders(&parsed)?,
        "reconcile" => resources_reconcile(&parsed)?,
        other => {
            return Err(UsageError::Message(format!(
                "unknown resources action {other:?}; expected plan, explain, costs, measure, memory, pressure, acquire, run, artifact-run, renew, release, list, reap, or reconcile"
            )));
        }
    }
    Ok(())
}
