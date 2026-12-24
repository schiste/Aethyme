//! The metrics file, its rows and the hook transport row.

use super::*;

/// `<main>/.aethyme/logs/command-metrics.jsonl`, its directory created.
pub(in super::super) fn command_metrics_path(
    main_root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if !crate::gc::metrics_trim::metrics_directories_are_real(main_root) {
        return None;
    }
    let dir = main_root.join(".aethyme/logs");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("command-metrics.jsonl"))
}

/// One command-metrics row, newline included. A row carrying `interrupted`
/// has the outcome `interrupted` whatever its exit status.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn command_metric_line(
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    session_id: Option<i64>,
    attribution: serde_json::Value,
    mut details: serde_json::Map<String, serde_json::Value>,
) -> String {
    let mut attribution = attribution;
    let latency_attribution = attribution
        .as_object_mut()
        .and_then(|fields| fields.remove("latency_attribution"));
    if let Some(latency_attribution) = latency_attribution {
        details.insert("latency_attribution".into(), latency_attribution);
    }
    details.insert("session_id".into(), serde_json::json!(session_id));
    details.insert("attribution".into(), attribution);
    if let Some(key) = super::super::scorecard::recording_key() {
        details.insert("measurement_cohort".into(), key.into());
    }
    // A wrapped command chose its own exit code, so 3 is not a refusal here.
    let wrapped = details
        .get("outcome_reason")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|reason| {
            [
                crate::scoreboard::WRAPPED_COMMAND_FAILED,
                crate::scoreboard::WRAPPED_COMMAND_SIGNALLED,
            ]
            .contains(&reason)
        });
    let outcome = if details.contains_key("interrupted") {
        "interrupted"
    } else if wrapped {
        "failed"
    } else {
        match exit {
            crate::exit_status::SUCCESS => "succeeded",
            crate::exit_status::OUTCOME_UNKNOWN => "outcome_unknown",
            crate::exit_status::REFUSED => "refused",
            crate::exit_status::ENVIRONMENT => "environment_failure",
            _ => "failed",
        }
    };
    details.insert("outcome".into(), serde_json::json!(outcome));
    // Every refused, failed, environment_failure and outcome_unknown row says
    // why, by a code derived from a typed error or, failing that, the exit
    // class. An interrupted row carries its `interrupted` object instead.
    if !matches!(outcome, "succeeded" | "interrupted") {
        details
            .entry("outcome_reason")
            .or_insert(crate::exit_status::fallback_reason_for_exit(exit).into());
    }
    if aethyme_engine::phase_spans::coverage::enabled() {
        evidence::attach(&mut details);
        let terminal = match (label, exit) {
            (name, _) if name.starts_with("knowledge.") => match details
                .get("knowledge_request")
                .and_then(|v| v["status"].as_str())
            {
                Some("partial") if exit == 0 => "partial",
                Some("stale" | "denied" | "blocked" | "approval_required") => "refused",
                Some("cancelled") => "cancelled",
                Some("ok") if exit == 0 => "succeeded",
                _ => "failed",
            },
            ("leases.wait", crate::exit_status::LEASE_WAIT_TIMED_OUT) => "timeout",
            ("leases.wait", crate::exit_status::LEASE_WAIT_CANCELLED) => "cancelled",
            ("leases.wait", crate::exit_status::LEASE_WAIT_GRANTED) => "succeeded",
            ("leases.wait", crate::exit_status::LEASE_WAIT_DECLINED) => "refused",
            _ => outcome,
        };
        let report = aethyme_engine::phase_spans::coverage::command(
            label,
            terminal,
            duration_ms.max(0) as u64,
            &details,
        );
        // A hook or maintenance run is a separate process from the request observer.
        // Report its high-water mark, excluding child processes, only for this opt-in.
        if (matches!(label, "hook.SessionStart" | "hook.UserPromptSubmit")
            || details.contains_key("knowledge_maintenance"))
            && let Some(bytes) = knowledge::peak_rss()
        {
            details.insert("peak_rss_bytes".into(), serde_json::json!(bytes));
        }
        details.insert("knowledge_coverage".into(), report);
    }
    compact_row_fields(&mut details);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let extra_fields = serde_json::to_string(&serde_json::Value::Object(details))
        .ok()
        .map(|json| json[1..json.len().saturating_sub(1)].to_string())
        .map(|fields| format!(",{fields}"))
        .unwrap_or_default();
    metric_line(ts, label, duration_ms, exit, output_bytes, &extra_fields)
}

/// Time between the plugin shim's start and this command's own clock: the
/// part of a hook the host waits for that no span can see. The shim names
/// itself; an inherited or mistaken value that is not the parent is ignored.
fn hook_shim_lead_ms(started: std::time::Instant) -> Option<u64> {
    let shim: i32 = std::env::var("AETHYME_HOOK_SHIM_PID").ok()?.parse().ok()?;
    #[cfg(unix)]
    if shim != std::os::unix::process::parent_id() as i32 {
        return None;
    }
    let began = crate::gates::process_started_at_ms(shim)?;
    let since_began = u64::try_from(crate::transcripts::now_ms().checked_sub(began)?).ok()?;
    since_began.checked_sub(started.elapsed().as_millis() as u64)
}

/// Record the actual hook transport result without changing its exit or stdout.
pub(crate) fn record_hook_metric(
    repo: Option<&str>,
    event: crate::agent_hook::HookEvent,
    started: std::time::Instant,
    output_bytes: u64,
    delivery: &'static str,
    spans: &crate::phase_telemetry::Recorder,
    resolved: Option<(std::path::PathBuf, i64)>,
) {
    let args = ["hook".into(), event.as_str().into()];
    if let Some((main, id)) = resolved
        && let Some(label) = safe_command_surface(&args)
    {
        let ended = std::time::Instant::now();
        let mut fields = with_spans(Default::default(), spans);
        fields.insert("hook_delivery".into(), delivery.into());
        fields.insert("hook_session_reused".into(), true.into());
        if let Some(lead) = hook_shim_lead_ms(started) {
            fields.insert("hook_shim_lead_ms".into(), lead.into());
        }
        if let Some(cpu) = process_cpu_ms() {
            fields.insert("cpu_ms".into(), cpu);
        }
        append_command_metric(
            &main,
            &label,
            (ended - started).as_millis() as i64,
            0,
            output_bytes,
            Some(id),
            spans.attribution(started, ended),
            fields,
        );
        return;
    }
    let cwd = repo.map_or_else(std::env::current_dir, |path| Ok(path.into()));
    if matches!(
        event,
        crate::agent_hook::HookEvent::PreToolUse | crate::agent_hook::HookEvent::PostToolUse
    ) && let Ok(cwd) = &cwd
        && let Some((main, _, session)) = crate::agent_hook::registered_hook_session(cwd)
        && let Some(label) = safe_command_surface(&args)
    {
        let ended = std::time::Instant::now();
        append_command_metric(
            &main,
            &label,
            (ended - started).as_millis() as i64,
            0,
            output_bytes,
            Some(session.id),
            spans.attribution(started, ended),
            with_spans(
                serde_json::Map::from_iter([("hook_delivery".into(), delivery.into())]),
                spans,
            ),
        );
        return;
    }
    let ended = std::time::Instant::now();
    if let Some(repo) = repo {
        set_metric_repository(std::path::Path::new(repo));
    }
    let mut details = serde_json::json!({ "hook_delivery": delivery });
    if let Some(lead) = hook_shim_lead_ms(started) {
        details["hook_shim_lead_ms"] = lead.into();
    }
    set_command_metric_details(details);
    record_command_metric(&args, 0, started, ended, output_bytes, spans);
}
