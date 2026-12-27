//! The history and logs commands.

use super::{read_store, required_id, root, store_failure};
use crate::environments::cli::{
    Failure, HISTORY_SCHEMA, LOGS_SCHEMA, Options, Output, environment_failure,
};
use crate::environments::logs::tail;
use crate::environments::store::StoreError;
use crate::exit_status;
use serde_json::json;

pub(in crate::environments) fn run_history(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let store = read_store()?.ok_or_else(|| store_failure(StoreError::NotFound(id.into())))?;
    let record = store.resolve(id).map_err(store_failure)?;
    let transitions = store
        .transitions(&record.env_id, options.limit)
        .map_err(store_failure)?;
    let mut text = String::new();
    for t in &transitions {
        text.push_str(&format!(
            "  #{} {} {} -> {} ({}, by {})\n",
            t.seq,
            t.at,
            t.from.map(|p| p.as_str()).unwrap_or("-"),
            t.to.as_str(),
            t.reason,
            t.actor
        ));
    }
    let value = json!({
        "schema": HISTORY_SCHEMA,
        "env_id": record.env_id,
        "transitions": transitions,
    });
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_logs(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let store = read_store()?.ok_or_else(|| store_failure(StoreError::NotFound(id.into())))?;
    let record = store.resolve(id).map_err(store_failure)?;
    let wanted = options.positional.get(1);
    let names: Vec<&str> = record
        .snapshot
        .components
        .iter()
        .map(|c| c.name.as_str())
        .filter(|name| wanted.is_none_or(|w| w == name))
        .collect();
    if let Some(wanted) = wanted
        && names.is_empty()
    {
        return Err(Failure {
            code: "unknown_component",
            message: format!("{} has no component {wanted:?}", record.env_id),
            next_action: format!(
                "pass one of: {}",
                record
                    .snapshot
                    .components
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            exit: exit_status::USAGE,
        });
    }
    let root = root()?;
    let mut text = String::new();
    let mut logs = Vec::new();
    for name in names {
        // One phase when asked; otherwise the runtime log (always, even when
        // empty) and every hook phase that has written something (#1522).
        let phases: Vec<&str> = match &options.phase {
            Some(phase) => vec![phase.as_str()],
            None => std::iter::once(super::super::logs::RUN_PHASE)
                .chain(
                    super::super::logs::HOOK_PHASES
                        .iter()
                        .copied()
                        .filter(|phase| {
                            super::super::logs::phase_log_path(&root, &record.env_id, name, phase)
                                .is_some_and(|path| path.exists())
                        }),
                )
                .collect(),
        };
        for phase in phases {
            let path = super::super::logs::phase_log_path(&root, &record.env_id, name, phase)
                .ok_or_else(|| {
                    environment_failure(format!(
                        "invalid log path for {}/{name} ({phase})",
                        record.env_id
                    ))
                })?;
            let lines = if options.last_run {
                super::super::logs::tail_last_run(&path, options.tail)
            } else {
                tail(&path, options.tail)
            }
            .map_err(|error| environment_failure(format!("{}: {error}", path.display())))?;
            text.push_str(&format!("== {name} {phase} ({})\n", path.display()));
            for line in &lines {
                text.push_str(line);
                text.push('\n');
            }
            logs.push(json!({
                "component": name,
                "phase": phase,
                "path": path,
                "lines": lines,
            }));
        }
    }
    let value = json!({
        "schema": LOGS_SCHEMA,
        "env_id": record.env_id,
        "logs": logs,
    });
    Ok((value, text, exit_status::SUCCESS))
}
