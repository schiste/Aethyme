//! Parsing the sync settings.

use super::*;

pub(super) fn parse_config(table: Option<&toml::Value>) -> (SyncConfig, Option<String>) {
    let mut config = SyncConfig::default();
    let Some(table) = table else {
        return (config, None);
    };
    let mut problems = Vec::new();
    let Some(table) = table.as_table() else {
        return (config, Some("[main_checkout] is not a table".into()));
    };
    if let Some(value) = table.get("auto_sync") {
        match value.as_bool() {
            Some(flag) => config.auto_sync = flag,
            None => problems.push("auto_sync must be true or false"),
        }
    }
    if let Some(value) = table.get("allow_filters") {
        match value.as_bool() {
            Some(flag) => config.allow_filters = flag,
            None => problems.push("allow_filters must be true or false"),
        }
    }
    if let Some(value) = table.get("regenerable_outputs") {
        match value.as_array().map(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        }) {
            Some(Some(globs)) => config.regenerable_outputs = globs,
            _ => problems.push("regenerable_outputs must be an array of strings"),
        }
    }
    let mut integer = |key: &str, minimum: u64, slot: &mut u64, problem: &'static str| {
        if let Some(value) = table.get(key) {
            match value.as_integer().and_then(|n| u64::try_from(n).ok()) {
                Some(n) if n >= minimum => *slot = n,
                _ => problems.push(problem),
            }
        }
    };
    integer(
        "sync_interval_minutes",
        0,
        &mut config.sync_interval_minutes,
        "sync_interval_minutes must be a non-negative integer",
    );
    integer(
        "behind_threshold_commits",
        1,
        &mut config.behind_threshold_commits,
        "behind_threshold_commits must be a positive integer",
    );
    integer(
        "behind_threshold_hours",
        1,
        &mut config.behind_threshold_hours,
        "behind_threshold_hours must be a positive integer",
    );
    integer(
        "stuck_hold_hours",
        1,
        &mut config.stuck_hold_hours,
        "stuck_hold_hours must be a positive integer",
    );
    integer(
        "stuck_behind_commits",
        1,
        &mut config.stuck_behind_commits,
        "stuck_behind_commits must be a positive integer",
    );
    let problem =
        (!problems.is_empty()).then(|| format!("[main_checkout]: {}", problems.join("; ")));
    (config, problem)
}
