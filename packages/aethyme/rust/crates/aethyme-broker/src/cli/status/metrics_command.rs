//! `broker metrics`.

use super::*;

/// `broker metrics`.
pub(in super::super) fn run_metrics(parsed: Parsed) -> Result<(), UsageError> {
    let output_format =
        parsed
            .output_format
            .as_deref()
            .unwrap_or(if parsed.json { "json" } else { "table" });
    if !matches!(output_format, "json" | "table") {
        return Err(UsageError::Message(
            "--format must be `json` or `table`".into(),
        ));
    }
    if parsed.json && output_format == "table" {
        return Err(UsageError::Message(
            "--json cannot be combined with --format table".into(),
        ));
    }
    if let Some(raw) = &parsed.scorecard {
        return super::super::scorecard::run(&parsed, raw, output_format);
    }
    let window_seconds = parse_metrics_window(parsed.window.as_deref().unwrap_or("24h"))?;
    let now = crate::audit::utc_now_ms();
    let from_ms =
        now.saturating_sub(i64::try_from(window_seconds.saturating_mul(1_000)).unwrap_or(i64::MAX));
    let since_utc = crate::audit::format_utc_ms(from_ms);
    let mut report = crate::metric_window::enabled().then(|| crate::metric_window::Report {
        window: crate::insights::Window {
            from_ms,
            until_ms: now,
        },
        series: Default::default(),
    });
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let repository_root = broker.main_root().to_path_buf();
    let optimization = broker.store().broker_optimization_metrics(
        &repository_root,
        &since_utc,
        window_seconds,
        report.as_mut(),
    )?;
    // Gate executions (pass/fail) vs cache hits with saved time.
    let executed = match report.as_mut() {
        Some(r) => broker.store().metric_gates(r)?,
        None => broker.store().gate_execution_totals()?,
    };
    let mut events = |kind: &'static str| match report.as_mut() {
        Some(r) => broker.store().metric_events(kind, r),
        None => broker
            .store()
            .events_after_filtered(0, i64::MAX, Some(kind)),
    };
    let cached = events("gate.cached")?;
    let saved_ms: i64 = cached
        .iter()
        .filter_map(|e| e.payload_json.as_deref())
        .filter_map(|p| serde_json::from_str::<serde_json::Value>(p).ok())
        .filter_map(|v| v.get("saved_ms").and_then(|s| s.as_i64()))
        .sum();
    let conflicts = events("merge.conflict")?.len();
    let overlaps = events("lease.overlap")?.len();

    // Command latency from the safe telemetry file.
    // (calls, total_ms, total_output_bytes, calls_that_recorded_bytes).
    // The last field matters because lines written before output
    // accounting existed carry no size; averaging over every call would
    // silently understate the cost of the ones that do.
    let mut commands: std::collections::BTreeMap<String, (i64, i64, i64, i64)> =
        std::collections::BTreeMap::new();
    let metrics_path = broker
        .main_root()
        .join(".aethyme/logs/command-metrics.jsonl");
    let observe = |v: &serde_json::Map<String, serde_json::Value>| {
        let name = v
            .get("command")
            .and_then(|c| c.as_str())
            .unwrap_or("?")
            .to_string();
        let ms = v.get("duration_ms").and_then(|d| d.as_i64()).unwrap_or(0);
        let bytes = v.get("output_bytes").and_then(|b| b.as_i64());
        let entry = commands.entry(name).or_insert((0, 0, 0, 0));
        entry.0 += 1;
        entry.1 += ms;
        if let Some(bytes) = bytes {
            entry.2 += bytes;
            entry.3 += 1;
        }
    };
    let by_release = if let Some(r) = report.as_mut() {
        crate::metric_window::history::read(
            &metrics_path,
            r.window,
            r.series.entry("commands").or_default(),
            observe,
        )
    } else if let Ok(text) = std::fs::read_to_string(&metrics_path) {
        let _span = crate::phase_telemetry::span("metrics_command_history");
        crate::scoreboard::summarize(text.lines(), observe)
    } else {
        serde_json::Value::Array(Vec::new())
    };

    const FAILURE_WINDOW_DAYS: i64 = 7;
    let failed = match report.as_mut() {
        Some(r) => broker
            .store()
            .metric_events(crate::events::BROKER_COMMAND_FAILED, r)?,
        None => broker.store().recent_events_of_kind(
            crate::events::BROKER_COMMAND_FAILED,
            now_ms() - FAILURE_WINDOW_DAYS * 24 * 60 * 60 * 1000,
            50_000,
        )?,
    };
    let failed: Vec<(String, u64, String, Option<String>)> = failed
        .iter()
        .filter_map(|event| {
            serde_json::from_str::<serde_json::Value>(event.payload_json.as_deref()?).ok()
        })
        .filter_map(|payload| {
            Some((
                payload.get("command_surface")?.as_str()?.to_string(),
                payload.get("exit_code")?.as_u64()?,
                payload
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("(no message recorded)")
                    .to_string(),
                payload
                    .get("failure_class")
                    .and_then(|class| class.as_str())
                    .map(str::to_string),
            ))
        })
        .collect();
    let wrapped_command_failures = failed
        .iter()
        .filter(|(_, _, _, class)| {
            class.as_deref() == Some(crate::scoreboard::WRAPPED_COMMAND_FAILED)
        })
        .count();
    let failure_reasons =
        crate::scoreboard::failure_reasons(failed.iter().map(|(command, exit, message, class)| {
            (command.as_str(), *exit, message.as_str(), class.as_deref())
        }));

    if output_format == "json" {
        let mut out = serde_json::json!({
            "optimization": optimization,
            "failure_reasons": {
                "window_days": FAILURE_WINDOW_DAYS,
                "failures": failed.len() - wrapped_command_failures,
                "wrapped_command_failures": wrapped_command_failures,
                "commands": failure_reasons,
            },
            "gates_executed": executed.iter().map(|(g, n, ms)| serde_json::json!({
                "gate": g, "runs": n, "total_ms": ms,
            })).collect::<Vec<_>>(),
            "gate_cache_hits": cached.len(),
            "gate_time_saved_ms": saved_ms,
            "conflicts_caught_pre_gate": conflicts,
            "overlaps_warned": overlaps,
            "commands": commands.iter().map(|(name, (count, ms, bytes, sized))| serde_json::json!({
                "command": name, "count": count, "total_ms": ms,
                "total_output_bytes": bytes, "output_sampled_calls": sized,
            })).collect::<Vec<_>>(),
            "by_release": by_release,
        });
        if let Some(r) = &report {
            out["measurement"] = r.json();
            out["failure_reasons"]["window_days"] =
                serde_json::json!(window_seconds as f64 / 86_400.0);
            out["failure_reasons"]["window_seconds"] = window_seconds.into();
        }
        out!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        if let Some(r) = &report {
            out!(
                "UTC window [{}, {})",
                since_utc,
                crate::audit::format_utc_ms(now)
            );
            for (name, sample) in &r.series {
                out!(
                    "  {name} {} n={} scanned={} excluded={} invalid={} unattributed={} truncated={}",
                    sample.state(),
                    sample.included,
                    sample.scanned,
                    sample.excluded,
                    sample.invalid,
                    sample.unattributed,
                    sample.truncated
                );
            }
            out!("  starvation is a live snapshot");
            for release in by_release.as_array().into_iter().flatten() {
                out!(
                    "  release {} calls={}",
                    release["aethyme_version"],
                    release["calls"]
                );
            }
            out!(
                "  failures={} wrapped={}",
                failed.len() - wrapped_command_failures,
                wrapped_command_failures
            );
        }
        let throughput = optimization.get("throughput").expect("metrics throughput");
        let conflicts = optimization.get("conflicts").expect("metrics conflicts");
        out!("Optimization metrics (last {}s):", window_seconds);
        out!(
            "  {} session(s), {} consolidated PR(s), compression {:.2}:1, {:.2} session(s)/hour",
            throughput["sessions_pushed"].as_u64().unwrap_or(0),
            throughput["consolidated_prs_pushed"].as_u64().unwrap_or(0),
            throughput["compression_ratio"].as_f64().unwrap_or(0.0),
            throughput["sessions_per_hour"].as_f64().unwrap_or(0.0),
        );
        out!(
            "  conflicts: {}/{} rebased session(s), {} train bisection(s)",
            conflicts["sessions_with_conflict"].as_u64().unwrap_or(0),
            conflicts["sessions_with_rebase"].as_u64().unwrap_or(0),
            conflicts["train_bisections"].as_u64().unwrap_or(0),
        );
        for (name, value) in [
            (
                "session lead",
                &optimization["latency_ms"]["session_lead_time"],
            ),
            ("gate", &optimization["latency_ms"]["gate_execution"]),
            ("rebase", &optimization["latency_ms"]["rebase_sync"]),
            (
                "conflict resolution",
                &optimization["latency_ms"]["conflict_resolution"],
            ),
        ] {
            out!(
                "  {name:<20} p50={}ms p95={}ms p99={}ms",
                metric_value(&value["p50"]),
                metric_value(&value["p95"]),
                metric_value(&value["p99"]),
            );
        }
        out!(
            "  starvation: {} active session(s)",
            optimization["starvation"]["count"].as_u64().unwrap_or(0),
        );
        out!("  conflict hotspots:");
        for hotspot in optimization["conflicts"]["conflict_hotspots"]
            .as_array()
            .into_iter()
            .flatten()
        {
            out!(
                "    {} ({})",
                hotspot["path"].as_str().unwrap_or("?"),
                hotspot["count"]
            );
        }
        out!("Gate executions:");
        for (gate, runs, ms) in &executed {
            out!("  {gate:<20} {runs} run(s), {ms}ms total");
        }
        out!(
            "Cache hits: {} (≈{}s of checks skipped)",
            cached.len(),
            saved_ms / 1000
        );
        out!("Conflicts caught before any gate ran: {conflicts}");
        out!("Overlap warnings: {overlaps}");
        out!("Broker command overhead:");
        for (name, (count, ms, bytes, sized)) in &commands {
            let output = if *sized == 0 {
                "output not sampled".to_string()
            } else {
                format!("{} per call", human_bytes((*bytes / sized.max(&1)) as u64))
            };
            out!(
                "  {name:<20} {count} call(s), {ms}ms total, {}ms avg, {output}",
                ms / count.max(&1),
            );
        }
        // Output size is what an agent pays per turn, so name the
        // worst offender rather than leaving it to be spotted in a table.
        if let Some((name, (_, _, bytes, sized))) = commands
            .iter()
            .filter(|(_, (_, _, _, sized))| *sized > 0)
            .max_by_key(|(_, (_, _, bytes, sized))| bytes / sized.max(&1))
        {
            out!(
                "Largest agent-facing output: {name} at {} per call over {sized} sampled call(s)",
                human_bytes((*bytes / sized.max(&1)) as u64)
            );
        }
    }
    Ok(())
}

fn metric_value(value: &serde_json::Value) -> String {
    value
        .as_i64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".into())
}

fn parse_metrics_window(value: &str) -> Result<u64, UsageError> {
    let (number, unit) = value.split_at(
        value
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(value.len()),
    );
    let amount = number
        .parse::<u64>()
        .ok()
        .filter(|amount| *amount > 0)
        .ok_or_else(|| {
            UsageError::Message("--window must be a positive duration such as 24h".into())
        })?;
    let multiplier = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        "w" => 604_800,
        _ => {
            return Err(UsageError::Message(
                "--window supports seconds, minutes, hours, days or weeks (s/m/h/d/w)".into(),
            ));
        }
    };
    amount
        .checked_mul(multiplier)
        .ok_or_else(|| UsageError::Message("--window is too large".into()))
}
