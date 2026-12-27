//! Verifying the session ahead of the merge.

use super::*;

pub(super) fn launch_preverify(
    checkout: &Path,
    session: i64,
    head: &str,
    base: &str,
) -> &'static str {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let _span = crate::phase_telemetry::span("gate_preverify_launch");
    let Ok(program) = std::env::current_exe() else {
        return "unavailable";
    };
    let worker = Command::new(program)
        .args([
            "broker",
            "submit",
            "preverify",
            head,
            base,
            "--session",
            &session.to_string(),
            "--json",
        ])
        .current_dir(checkout)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let Ok(mut worker) = worker else {
        return "unavailable";
    };
    std::thread::spawn(move || {
        crate::warn_unrecorded("reap the early-verification worker", worker.wait());
    });
    "scheduled"
}

pub(in super::super) fn run_preverify(parsed: Parsed) -> Result<(), UsageError> {
    let id = parsed
        .session
        .ok_or_else(|| UsageError::Message("submit preverify requires --session <id>".into()))?;
    if parsed.read_only_snapshot {
        return Err(super::super::read_only_refusal(
            &parsed,
            "broker submit preverify",
            "run it from the live session worktree",
        ));
    }
    if parsed.no_cache {
        return Err(UsageError::Message(
            "submit preverify uses the reusable gate cache".into(),
        ));
    }
    let _span = crate::phase_telemetry::span("gate_preverify");
    let result = open_broker(false).and_then(|mut broker| {
        Ok(broker.preverify_published_head(id, &parsed.positional[1], &parsed.positional[2])?)
    });
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            crate::phase_telemetry::attach(
                "early_verification",
                serde_json::json!({ "state": "error" }),
            );
            return Err(error);
        }
    };
    crate::phase_telemetry::attach("early_verification", result.metric_details());
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        out!("Early verification {}", result.state());
    }
    Ok(())
}
