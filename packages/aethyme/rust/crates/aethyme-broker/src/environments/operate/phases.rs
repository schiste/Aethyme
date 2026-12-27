//! The down, destroy, park and wake commands.

use super::{describe, lifecycle_failure, open, required_id};
use crate::environments::cli::{DOWN_SCHEMA, Failure, Options, Output, PARK_SCHEMA, WAKE_SCHEMA};
use crate::exit_status;
use serde_json::json;
use std::time::Duration;

pub(in crate::environments) fn run_down(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (mut lifecycle, _) = open("env down", false)?;
    let record = lifecycle.down(&id, None).map_err(lifecycle_failure)?;
    let (mut value, text) = describe(&lifecycle, &record);
    value["schema"] = json!(DOWN_SCHEMA);
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_destroy(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let abandon = match (options.retry, options.abandon, options.reason.as_deref()) {
        (true, false, None) => None,
        (false, true, Some(reason)) if !reason.trim().is_empty() => Some(reason.to_string()),
        _ => {
            return Err(Failure {
                code: "usage",
                message: "env destroy needs exactly one of --retry, or --abandon --reason <text>".into(),
                next_action: "pass --retry to run destroy again, or --abandon --reason \"why the resources are already gone\"".into(),
                exit: exit_status::USAGE,
            });
        }
    };
    let (mut lifecycle, _) = open("env destroy", false)?;
    let record = lifecycle
        .down(&id, abandon.as_deref())
        .map_err(lifecycle_failure)?;
    let (mut value, text) = describe(&lifecycle, &record);
    value["schema"] = json!(DOWN_SCHEMA);
    value["abandoned"] = json!(abandon.is_some());
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_park(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (mut lifecycle, _) = open("env park", false)?;
    let record = lifecycle.park(&id, "park").map_err(lifecycle_failure)?;
    let (mut value, text) = describe(&lifecycle, &record);
    value["schema"] = json!(PARK_SCHEMA);
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_wake(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (mut lifecycle, warning) = open("env wake", true)?;
    let record = lifecycle
        .wake(&id, Duration::from_secs(options.wait_seconds))
        .map_err(lifecycle_failure)?;
    let (mut value, mut text) = describe(&lifecycle, &record);
    if let Some(warning) = &warning {
        value["warning"] = json!(warning);
        text.push_str(&format!("warning: {warning}\n"));
    }
    value["schema"] = json!(WAKE_SCHEMA);
    Ok((value, text, exit_status::SUCCESS))
}
