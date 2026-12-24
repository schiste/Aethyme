//! The restart, touch, pin and unpin commands.

use super::{describe, lifecycle_failure, open, required_id};
use crate::environments::ENVIRONMENTS_FILE;
use crate::environments::cli::{
    Failure, Options, Output, PIN_SCHEMA, RESTART_SCHEMA, TOUCH_SCHEMA, environment_failure,
};
use crate::exit_status;
use serde_json::json;
use std::time::Duration;

pub(in crate::environments) fn run_restart(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (mut lifecycle, _) = open("env restart", false)?;
    let (record, restarted) = lifecycle
        .restart(&id, options.positional.get(1).map(String::as_str))
        .map_err(lifecycle_failure)?;
    let (mut value, mut text) = describe(&lifecycle, &record);
    value["schema"] = json!(RESTART_SCHEMA);
    value["restarted"] = json!(restarted);
    text.push_str(&format!("restarted: {}\n", restarted.join(", ")));
    Ok((value, text, exit_status::SUCCESS))
}

pub(in crate::environments) fn run_touch(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (lifecycle, _) = open("env touch", false)?;
    let record = lifecycle
        .store
        .resolve(&id)
        .map_err(|error| lifecycle_failure(error.into()))?;
    super::super::activity::touch(&lifecycle.root, &record.env_id)
        .map_err(|error| environment_failure(format!("touch {}: {error}", record.env_id)))?;
    let at = super::super::activity::now_ms();
    Ok((
        json!({ "schema": TOUCH_SCHEMA, "env_id": record.env_id, "at": at }),
        format!("touched {}\n", record.env_id),
        exit_status::SUCCESS,
    ))
}

pub(in crate::environments) fn run_pin(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (Some(seconds), Some(reason)) = (options.pin_seconds, options.reason.as_deref()) else {
        return Err(Failure {
            code: "usage",
            message: "env pin needs --for <seconds> and --reason <text>".into(),
            next_action: "e.g. aethyme env pin <id> --for 3600 --reason \"demo\"".into(),
            exit: exit_status::USAGE,
        });
    };
    // The host may cap pins below the 24 h ceiling (#1293).
    let (_, host) = super::super::load_host_file().map_err(|error| Failure {
        code: "host_settings_unreadable",
        message: format!("host settings: {error}"),
        next_action: "make the host environments.toml readable, then retry the pin".into(),
        exit: exit_status::ENVIRONMENT,
    })?;
    let host = host.value.map_err(|diagnostic| Failure {
        code: "host_settings_invalid",
        message: diagnostic.render(),
        next_action: "correct the host environments.toml before requesting a pin".into(),
        exit: exit_status::REFUSED,
    })?;
    let cap = host
        .max_pin_seconds
        .unwrap_or(super::super::activity::MAX_PIN.as_secs());
    let max_pin = super::super::activity::MAX_PIN.as_secs();
    if cap != 0 && !(60..=max_pin).contains(&cap) {
        return Err(Failure {
            code: "invalid_host_setting",
            message: format!("max_pin_seconds must be 0 or between 60 and {max_pin}, found {cap}"),
            next_action: format!(
                "set max_pin_seconds to 0 (disable new pins) or a value from 60 through {max_pin}"
            ),
            exit: exit_status::REFUSED,
        });
    }
    if seconds > cap {
        return Err(Failure {
            code: "pin_too_long",
            message: format!("env pin --for {seconds} exceeds this host's max_pin_seconds ({cap})"),
            next_action: format!(
                "pin for at most {cap} seconds, or raise max_pin_seconds in the host environments.toml"
            ),
            exit: exit_status::USAGE,
        });
    }
    let (mut lifecycle, _) = open("env pin", false)?;
    // The repository may cap pins further; it never raises the host's cap.
    let target = lifecycle
        .store
        .resolve(&id)
        .map_err(|error| lifecycle_failure(error.into()))?;
    if let Some(repository_cap) = target.snapshot.max_pin_seconds
        && seconds > repository_cap
    {
        return Err(Failure {
            code: "pin_too_long",
            message: format!(
                "env pin --for {seconds} exceeds the repository's max_pin_seconds ({repository_cap}) in {ENVIRONMENTS_FILE}"
            ),
            next_action: format!(
                "pin for at most {repository_cap} seconds, or raise max_pin_seconds in {ENVIRONMENTS_FILE}"
            ),
            exit: exit_status::USAGE,
        });
    }
    let record = lifecycle
        .pin(&id, Duration::from_secs(seconds), reason)
        .map_err(lifecycle_failure)?;
    Ok((
        json!({
            "schema": PIN_SCHEMA,
            "env_id": record.env_id,
            "pinned_until": record.pinned_until,
            "reason": record.pin_reason,
        }),
        format!("{} pinned until {:?}\n", record.env_id, record.pinned_until),
        exit_status::SUCCESS,
    ))
}

pub(in crate::environments) fn run_unpin(options: &Options) -> Result<Output, Failure> {
    let id = required_id(options)?;
    let (mut lifecycle, _) = open("env unpin", false)?;
    let record = lifecycle.unpin(&id).map_err(lifecycle_failure)?;
    Ok((
        json!({ "schema": PIN_SCHEMA, "env_id": record.env_id, "pinned_until": null }),
        format!("{} unpinned\n", record.env_id),
        exit_status::SUCCESS,
    ))
}
