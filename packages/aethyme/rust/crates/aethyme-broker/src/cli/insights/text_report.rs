//! The text form of the report.

use super::*;

/// Render the text form.
pub(super) fn render(report: &InsightsReport) -> String {
    let mut out = String::new();
    out.push_str("Aethyme insights\n\n");
    // First, because every duration below is measured against it.
    out.push_str(&format!(
        "Active time counts gaps under {} of silence as working and splits above it.\n\n",
        minutes(report.idle_gap_ms)
    ));

    if let Some(window) = report.window {
        out.push_str(&format!(
            "Window: {} to {} ({:.1} days)\n",
            timestamp(window.from_ms),
            timestamp(window.until_ms),
            window_days(report)
        ));
    } else {
        out.push_str("Window: all recorded history (no per-day rates: there is no denominator)\n");
    }
    out.push_str(&format!(
        "Sessions counted: {}\n\n",
        report.coverage.sessions
    ));

    out.push_str("Funnel\n");
    let funnel = &report.funnel;
    out.push_str(&format!("  registered    {}\n", funnel.registered));
    out.push_str(&format!("  submitted     {}\n", funnel.submitted));
    out.push_str(&format!("  verified      {}\n", funnel.verified));
    out.push_str(&format!("  landed        {}\n", funnel.landed));
    out.push_str(&format!("  pr opened     {}\n", funnel.pr_opened));
    out.push_str(&format!("  pr merged     {}\n", funnel.pr_merged));
    if let Some(rates) = &funnel.per_day {
        out.push_str(&format!(
            "  per day: registered {:.2}, landed {:.2}\n",
            rates.registered, rates.landed
        ));
    }

    out.push_str("\nTime to stage\n");
    out.push_str(&format!(
        "  register -> submit  {}\n",
        duration(&funnel.to_submit_ms)
    ));
    out.push_str(&format!(
        "  submit -> verify    {}\n",
        duration(&funnel.to_verify_ms)
    ));
    out.push_str(&format!(
        "  verify -> landed    {}\n",
        duration(&funnel.to_land_ms)
    ));
    out.push_str(&format!(
        "  landed -> pr merge  {}\n",
        duration(&funnel.to_pr_merge_ms)
    ));

    out.push_str("\nOutcomes\n");
    let outcomes = &report.outcomes;
    out.push_str(&format!("  landed {}\n", outcomes.landed));
    out.push_str(&format!("  rejected {}\n", outcomes.rejected));
    out.push_str(&format!("  superseded {}\n", outcomes.superseded));
    out.push_str(&format!("  conflicted {}\n", outcomes.conflicted));
    out.push_str(&format!("  unsubmitted {}\n", outcomes.unsubmitted));
    out.push_str(&format!("  in flight {}\n", outcomes.in_flight));

    out.push_str("\nCoverage\n");
    let coverage = &report.coverage;
    out.push_str(&format!(
        "  sessions with recorded activity   {} of {}\n",
        coverage.sessions_with_activity, coverage.sessions
    ));
    if coverage.sessions_without_activity > 0 {
        // Stated as what it is: the table did not exist yet, so those sessions
        // have no active time rather than zero of it.
        out.push_str(&format!(
            "  sessions without active time      {} (recorded before activity tracking; unknown, not zero)\n",
            coverage.sessions_without_activity
        ));
    }
    out.push_str(&format!(
        "  pull requests with open time      {}\n",
        coverage.prs_with_open_time
    ));
    if coverage.prs_without_open_time > 0 {
        out.push_str(&format!(
            "  pull requests without open time   {} (open time unrecorded; time-to-merge unknown)\n",
            coverage.prs_without_open_time
        ));
    }

    out.push_str("\nGates\n");
    let gates = &report.gates;
    out.push_str(&format!(
        "  runs {} (cached {}), saved {}\n",
        gates.runs,
        gates.cached,
        duration_ms(gates.cached_saved_ms)
    ));
    out.push_str(&format!(
        "  cache misses {}, hit rate {}\n",
        gates.cache_misses,
        rate(gates.cache_hit_rate)
    ));
    out.push_str(&format!("  pass rate {}\n", rate(gates.pass_rate)));
    out.push_str(&format!("  execute  {}\n", duration(&gates.execute_ms)));
    out.push_str(&format!(
        "  wait     {} (lock and resource acquisition, not the command)\n",
        duration(&gates.wait_ms)
    ));
    out.push_str(&format!(
        "  startup  {} (spawn to first byte)\n",
        duration(&gates.first_output_ms)
    ));

    out.push_str("\nCoordination\n");
    let coordination = &report.coordination;
    out.push_str(&format!(
        "  overlaps warned        {}\n",
        coordination.overlaps_warned
    ));
    out.push_str(&format!(
        "  conflicts caught       {} (before gates ran)\n",
        coordination.conflicts_caught_pre_gate
    ));
    out.push_str(&format!(
        "  out-of-lease writes    {}\n",
        coordination.out_of_lease_writes
    ));
    out.push_str(&format!(
        "  gate failures that are not the code: environment {}, contention {}, timeout {}\n",
        coordination.environment_failures,
        coordination.resource_contention_failures,
        coordination.timeout_failures
    ));

    if !report.gates_by_name.is_empty() {
        out.push_str("\nGates by name\n");
        for (name, summary) in &report.gates_by_name {
            out.push_str(&format!(
                "  {:<24} runs {:>5}  pass {}  execute {}\n",
                name,
                summary.runs,
                rate(summary.pass_rate),
                duration(&summary.execute_ms)
            ));
        }
    }

    let operations = &report.operations;
    out.push_str("\nCoordinated operations\n");
    out.push_str(&format!(
        "  succeeded {}, failed {}, outcome unknown {}\n",
        operations.succeeded, operations.failed, operations.outcome_unknown
    ));
    if operations.outcome_unknown > 0 {
        out.push_str(
            "  An unknown outcome means a write may have applied. Reconcile with\n  \
             `aethyme broker advanced operations reconcile` before trusting the counts.\n",
        );
    }

    if !report.pull_requests.is_empty() {
        out.push_str("\nPull requests\n");
        for pull_request in &report.pull_requests {
            out.push_str(&format!(
                "  {}#{}  opened {}  merged {}  to merge {}\n",
                pull_request.repository,
                pull_request.pr_number,
                optional_timestamp(pull_request.opened_at),
                optional_timestamp(pull_request.merged_at),
                optional_duration(pull_request.to_merge_ms),
            ));
        }
        if report.pull_requests_truncated {
            out.push_str(&format!(
                "  ... {} of {} shown; raise --pull-request-limit for the rest\n",
                report.pull_requests.len(),
                report.pull_requests_total
            ));
        }
    }

    if !report.sessions.is_empty() {
        out.push_str("\nRecent sessions\n");
        for session in &report.sessions {
            out.push_str(&format!(
                "  #{:<6} {:<12} {:<9} wall {:>10}  active {:>10}  signals {}\n",
                session.session_id,
                session.origin.as_str(),
                session.outcome.as_str(),
                optional_duration(session.wall_clock_ms),
                optional_duration(session.active_ms),
                session.signals,
            ));
        }
        if report.sessions_truncated {
            out.push_str(&format!(
                "  ... {} of {} shown; raise --session-limit for the rest\n",
                report.sessions.len(),
                report.sessions_total
            ));
        }
    }

    out.push_str(
        "\nThese figures describe the broker and the pipeline. They are not a\n\
         measure of any person: a session's wall-clock includes every pause in it.\n",
    );
    out
}

fn rate(value: Option<f64>) -> String {
    value.map_or_else(
        || "unmeasured".to_string(),
        |value| format!("{:.1}%", value * 100.0),
    )
}
