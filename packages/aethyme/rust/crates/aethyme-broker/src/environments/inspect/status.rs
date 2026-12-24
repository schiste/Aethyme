//! The status and list commands.

use super::{
    read_store, root, store_failure, summary, summary_line, supervisor_line, supervisor_status,
};
use crate::environments::cli::{Failure, LIST_SCHEMA, Options, Output, STATUS_SCHEMA, workspace};
use crate::environments::logs::environments_directory;
use crate::environments::store::{EnvironmentRecord, StoreError};
use crate::environments::supervisor::{self};
use crate::exit_status;
use serde_json::{Value, json};

pub(in crate::environments) fn run_status(options: &Options) -> Result<Output, Failure> {
    let supervisor = supervisor_status()?;
    let store = read_store()?;
    if let Some(id) = options.positional.first() {
        let Some(store) = store else {
            return Err(store_failure(StoreError::NotFound(id.clone())));
        };
        let record = store.resolve(id).map_err(store_failure)?;
        let components = store.components(&record.env_id).map_err(store_failure)?;
        let transitions = store
            .transitions(&record.env_id, 10)
            .map_err(store_failure)?;
        let mut text = summary_line(&record);
        for component in &components {
            text.push_str(&format!(
                "    {:<12} {:<10} {} (attempt {})\n",
                component.component,
                component.runtime,
                component.phase.as_str(),
                component.attempt
            ));
        }
        if let Some(error) = &record.last_error {
            text.push_str(&format!("  last error: {error}\n"));
        }
        text.push_str(&supervisor_line(&supervisor));
        // Each listening component's URL, entry path included (#1292).
        let urls = environments_directory()
            .map(|root| super::super::lifecycle::component_urls(&root, &record))
            .unwrap_or_default();
        for (component, url) in &urls {
            text.push_str(&format!("    {component}: {url}\n"));
        }
        let value = json!({
            "schema": STATUS_SCHEMA,
            "environment": summary(&record),
            "urls": urls,
            "components": components,
            "recent_transitions": transitions,
            "supervisor": supervisor,
        });
        return Ok((value, text, exit_status::SUCCESS));
    }
    let workspace = workspace(options)?;
    let fingerprint = crate::console::worktree_fingerprint(&workspace.worktree_root);
    let records: Vec<EnvironmentRecord> = match &store {
        None => Vec::new(),
        Some(store) => store
            .list(None)
            .map_err(store_failure)?
            .into_iter()
            .filter(|record| record.worktree_fingerprint == fingerprint)
            .collect(),
    };
    let mut text = if records.is_empty() {
        "no environments for this worktree\n".to_string()
    } else {
        format!("{} environment(s) for this worktree:\n", records.len())
    };
    for record in &records {
        text.push_str(&summary_line(record));
    }
    // Advisory (#1216): an environment below what this worktree's changes
    // now need. Best effort: no valid file or no git means no advisory.
    let inference = super::super::load_repository_file(&workspace.worktree_root)
        .ok()
        .flatten()
        .and_then(|loaded| loaded.value.ok())
        .and_then(|file| {
            let (_, changed) = super::super::infer::changed_paths(&workspace.worktree_root).ok()?;
            let inference = super::super::infer::infer(&file, &changed).ok()?;
            Some((file, inference))
        });
    let mut below = Vec::new();
    if let Some((file, inference)) = &inference {
        for record in &records {
            if record.phase.retains_worktree()
                && super::super::infer::profile_rank(file, &record.profile)
                    .is_some_and(|rank| rank < inference.rank)
            {
                below.push(record.env_id.clone());
                text.push_str(&format!(
                    "advisory: {} ({}) is below the inferred minimum {}; `aethyme env up` replaces it\n",
                    record.env_id, record.profile, inference.minimum
                ));
            }
        }
    }
    text.push_str(&supervisor_line(&supervisor));
    let value = json!({
        "schema": STATUS_SCHEMA,
        "environments": records.iter().map(summary).collect::<Vec<_>>(),
        "inferred_minimum": inference.as_ref().map(|(_, i)| i.minimum.clone()),
        "below_inferred_minimum": below,
        "supervisor": supervisor,
    });
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_list(options: &Options) -> Result<Output, Failure> {
    let store = read_store()?;
    let repository = if options.all {
        None
    } else {
        let workspace = workspace(options)?;
        Some(crate::gates::git_origin_fingerprint(&workspace.repo))
    };
    let records = match &store {
        None => Vec::new(),
        Some(store) => store.list(repository.as_deref()).map_err(store_failure)?,
    };
    let mut text = if records.is_empty() {
        "no environments recorded\n".to_string()
    } else {
        String::new()
    };
    for record in &records {
        text.push_str(&summary_line(record));
    }
    let memory: Vec<Value> = records
        .iter()
        .map(|record| {
            // Current footprint only: an active environment's recent
            // measurement. Parked or stopped ones use no memory, and an old
            // or unmeasurable sample is not a footprint.
            let now = super::super::activity::now_ms();
            let stale = 3 * super::super::metrics::SAMPLE_INTERVAL.as_millis() as i64;
            store
                .as_ref()
                .filter(|_| record.phase == super::super::store::EnvironmentPhase::Active)
                .and_then(|store| store.latest_sample(&record.env_id).ok().flatten())
                .filter(|sample| sample.method != "none" && now - sample.sampled_at <= stale)
                .map_or(Value::Null, |sample| json!(sample))
        })
        .collect();
    let environments: Vec<Value> = records
        .iter()
        .zip(memory)
        .map(|(record, memory)| {
            let mut value = summary(record);
            value["memory"] = memory;
            value
        })
        .collect();
    let value = json!({
        "schema": LIST_SCHEMA,
        "scope": if options.all { "host" } else { "repository" },
        "environments": environments,
    });
    Ok((value, text, exit_status::SUCCESS))
}
