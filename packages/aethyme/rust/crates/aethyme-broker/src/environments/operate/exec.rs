//! The exec command.

use super::{describe, lifecycle_failure, open};
use crate::environments::cli::Failure;
use crate::exit_status;
use serde_json::json;
use std::time::Duration;

fn refuse(failure: &Failure) -> u8 {
    eprintln!(
        "{}",
        json!({
            "schema": super::super::cli::ERROR_SCHEMA,
            "code": failure.code,
            "message": failure.message,
            "next_action": failure.next_action,
        })
    );
    failure.exit
}

/// `env exec <id> -- <command...>`: run an agent's command against the
/// environment. Its stdio is passed through and the exit status is the
/// command's. A refusal is one `aethyme.env-error/v1` line on stderr, so it
/// never mixes with the command's own stdout.
pub(in crate::environments) fn run_exec(rest: &[String]) -> u8 {
    let usage = Failure {
        code: "usage",
        message: "env exec needs exactly one id, then `--`, then a command".into(),
        next_action: "e.g. aethyme env exec <id> -- cargo test".into(),
        exit: exit_status::USAGE,
    };
    let Some(split) = rest.iter().position(|arg| arg == "--") else {
        return refuse(&usage);
    };
    let (head, command) = (&rest[..split], &rest[split + 1..]);
    let (Some(id), Some((program, arguments))) = (head.first(), command.split_first()) else {
        return refuse(&usage);
    };
    if head.len() != 1 {
        return refuse(&usage);
    }
    let (mut lifecycle, _) = match open("env exec", true) {
        Ok(opened) => opened,
        Err(failure) => return refuse(&failure),
    };
    let record = match lifecycle.store.resolve(id) {
        Ok(record) if record.phase == super::super::store::EnvironmentPhase::Parked => {
            match lifecycle.wake(&record.env_id, Duration::from_secs(300)) {
                Ok(record) => record,
                Err(error) => return refuse(&lifecycle_failure(error)),
            }
        }
        Ok(record) if record.phase == super::super::store::EnvironmentPhase::Active => record,
        Ok(record) => {
            return refuse(&Failure {
                code: "wrong_phase",
                message: format!("environment {} is {}", record.env_id, record.phase.as_str()),
                next_action: "run `aethyme env up` first".into(),
                exit: exit_status::REFUSED,
            });
        }
        Err(error) => return refuse(&lifecycle_failure(error.into())),
    };
    let (described, _) = describe(&lifecycle, &record);
    let mut child = std::process::Command::new(program);
    child.args(arguments);
    if let Some(variables) = described["variables"].as_object() {
        for (key, value) in variables {
            if let Some(value) = value.as_str() {
                child.env(key, value);
            }
        }
    }
    let mut child = match child.spawn() {
        Ok(child) => child,
        Err(error) => {
            return refuse(&Failure {
                code: "spawn_failed",
                message: format!("{program}: {error}"),
                next_action: "check the command and PATH".into(),
                exit: exit_status::ENVIRONMENT,
            });
        }
    };
    // Busy for the command's whole life: never parked under a running test.
    let marker = super::super::activity::BusyMarker::register(
        &lifecycle.root,
        &record.env_id,
        child.id() as i32,
    );
    if let Err(error) = &marker {
        eprintln!(
            "warning: aethyme could not mark {} busy: {error}",
            record.env_id
        );
    }
    crate::warn_unrecorded(
        "record activity",
        super::super::activity::touch(&lifecycle.root, &record.env_id),
    );
    let status = child.wait();
    crate::warn_unrecorded(
        "record activity",
        super::super::activity::touch(&lifecycle.root, &record.env_id),
    );
    drop(marker);
    match status {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(exit_status::FAILED),
        Err(error) => refuse(&Failure {
            code: "wait_failed",
            message: error.to_string(),
            next_action: "rerun the command".into(),
            exit: exit_status::ENVIRONMENT,
        }),
    }
}
