//! The `aethyme hook <event>` entry points: read the event, print the envelope.

use super::*;
use std::io::{Read, Write};

/// Run one event. Returns the process exit code.
///
/// Never fails loudly: a hook that errors is a hook that breaks the
/// agent surface it was meant to help. Anything unexpected — no broker
/// database, an unreadable repository, a malformed event — exits 0 with
/// no output, and the agent proceeds exactly as it would have without
/// the plugin installed.
pub fn run(args: &[String]) -> u8 {
    run_with_optional_build_banner(args, None)
}

/// Run one event with the build banner captured by the CLI that launched this hook.
///
/// SessionStart uses it to compare this process with the router selected by PATH.
pub fn run_with_build_banner(args: &[String], running_build_banner: &str) -> u8 {
    run_with_optional_build_banner(args, Some(running_build_banner))
}

fn run_with_optional_build_banner(args: &[String], running_build_banner: Option<&str>) -> u8 {
    // The compatibility shim probes before streaming. Older routers answer
    // unknown hook events silently, so they retain the buffered fallback.
    if args
        .first()
        .is_some_and(|arg| arg == "__stream_protocol_v1")
    {
        println!("aethyme-hook-stream-v1");
        return 0;
    }
    let Some(event) = args.first().map(String::as_str).and_then(HookEvent::parse) else {
        // Includes `--help` and every future event this binary predates.
        // An older CLI must stay silent in front of a newer plugin.
        return 0;
    };

    let repo = parse_repo_flag(&args[1..]);
    use crate::telemetry_config::OutputMode;
    let mode = crate::telemetry_config::output_mode();
    let sample = match mode {
        OutputMode::SampleHooks => crate::cli::HookSample::draw(repo.as_deref(), event),
        OutputMode::Full | OutputMode::Disabled => None,
    };
    let measurement = (mode == OutputMode::Full || sample.is_some()).then(|| {
        (
            std::time::Instant::now(),
            crate::phase_telemetry::Recorder::default(),
        )
    });
    let _recording = measurement
        .as_ref()
        .map(|(_, spans)| crate::phase_telemetry::install(spans.clone()));
    let mut payload = String::new();
    // Drain stdin before any early return: the caller writes the event
    // there and an unread pipe can surface as an error on their side.
    let _ = std::io::stdin().read_to_string(&mut payload);
    let event_json: serde_json::Value =
        serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null);

    if event == HookEvent::SessionStart {
        identity::remember(repo.as_deref());
    }
    let mut resolved = None;
    let outcome = {
        let _span = crate::phase_telemetry::span("hook_dispatch");
        decide(
            event,
            repo.as_deref(),
            &event_json,
            running_build_banner,
            &mut resolved,
        )
    };
    let (bytes, delivery) = match outcome {
        Some(outcome) => {
            if let Some(envelope) = outcome.envelope(event) {
                let stdout = std::io::stdout();
                let mut output = stdout.lock();
                if writeln!(output, "{envelope}")
                    .and_then(|_| output.flush())
                    .is_ok()
                {
                    acknowledge_peer_views();
                    let delivery = if matches!(outcome, HookOutcome::Deny(_)) {
                        "denied"
                    } else {
                        "context"
                    };
                    (envelope.len() as u64 + 1, delivery)
                } else {
                    (0, "output_error")
                }
            } else {
                (0, "silent")
            }
        }
        None => (0, "unavailable"),
    };
    if let Some((started, spans)) = measurement {
        match sample {
            Some(sample) => sample.record(event, started, bytes, delivery, &spans),
            None => crate::cli::record_hook_metric(
                repo.as_deref(),
                event,
                started,
                bytes,
                delivery,
                &spans,
                resolved,
            ),
        }
    }
    0
}

pub(super) fn parse_repo_flag(rest: &[String]) -> Option<String> {
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if arg == "--repo" {
            return iter.next().cloned();
        }
        if let Some(value) = arg.strip_prefix("--repo=") {
            return Some(value.to_string());
        }
    }
    None
}
