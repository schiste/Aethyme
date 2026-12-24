//! `broker advanced insights`: how long work takes and whether it lands.
//!
//! A read-only view over the broker's own history, assembled by
//! [`crate::insights`]. Distinct from `broker advanced metrics`, which
//! accounts for what the broker *cost* (gate executions against cache hits);
//! this one reports what the pipeline *did*.
//!
//! Report-only, like `metrics`: reading this writes nothing, which is what
//! makes two snapshots comparable and lets the command be run from cron or a
//! dashboard without perturbing what it measures.
//!
//! The rendering rule that governs both forms: a figure the broker has not
//! measured prints as absent, never as zero, and a number that depends on a
//! threshold carries that threshold. Active time means nothing without the idle
//! gap that split the intervals, so the gap is on the first line of the text
//! output and a field in the JSON.

use crate::cli::{Parsed, UsageError};
use crate::cli_output::out;
use crate::insights::{
    self, DurationSummary, InsightsInput, InsightsQuery, InsightsReport, PullRequestObservation,
    SessionInsightRow,
};

mod assembly;
mod attribution;
mod durations;
mod text_report;
mod timestamps;

use assembly::assemble;
#[cfg(test)]
use assembly::cached_gate_totals;
use durations::duration;
use durations::duration_ms;
use durations::minutes;
use durations::optional_duration;
use text_report::render;
use timestamps::optional_timestamp;
use timestamps::timestamp;
pub(crate) use timestamps::timestamp_millis;

/// Largest `--session-limit` a caller may ask for.
///
/// The funnel is computed over every session in the window regardless; only the
/// per-session row list is bounded, and a bound this large keeps one invocation
/// from printing a repository's entire history.
const MAX_SESSION_ROWS: usize = 500;

/// Same ceiling for pull request rows.
const MAX_PULL_REQUEST_ROWS: usize = 500;

/// Default window when `--days` is absent.
///
/// Thirty days is long enough for a rate to mean something and short enough
/// that the retention window for gate rows (also 30 days by default) has not
/// quietly truncated the gates half of the report. A caller who wants all
/// history asks for it explicitly with `--days 0`.
const DEFAULT_WINDOW_DAYS: i64 = 30;

/// `broker advanced insights`.
pub(super) fn run_insights(parsed: Parsed) -> Result<(), UsageError> {
    let days = parsed.days.unwrap_or(DEFAULT_WINDOW_DAYS);
    if days < 0 {
        // Without this, a negative window fails the `days > 0` filter below and
        // silently reports all history — a typo answered as `--days 0`.
        return Err(UsageError::Message(
            "--days must not be negative (0 means all history)".into(),
        ));
    }
    let session_limit = bounded(
        "--session-limit",
        parsed.session_limit,
        50,
        MAX_SESSION_ROWS,
    )?;
    let pull_request_limit = bounded(
        "--pull-request-limit",
        parsed.pull_request_limit,
        50,
        MAX_PULL_REQUEST_ROWS,
    )?;

    let (report, task_costs) = assemble(days, session_limit, pull_request_limit)?;

    if parsed.json {
        #[derive(serde::Serialize)]
        struct Output<'a> {
            #[serde(flatten)]
            report: &'a InsightsReport,
            task_attribution: &'a attribution::TaskCosts,
        }
        out!(
            "{}",
            serde_json::to_string_pretty(&Output {
                report: &report,
                task_attribution: &task_costs,
            })?
        );
        return Ok(());
    }
    out!("{}", render(&report).trim_end());
    out!("{}", task_costs.render());
    Ok(())
}

fn bounded(
    flag: &str,
    value: Option<i64>,
    default: usize,
    max: usize,
) -> Result<usize, UsageError> {
    match value {
        None => Ok(default),
        Some(raw) if raw < 0 => Err(UsageError::Message(format!("{flag} must not be negative"))),
        Some(raw) => Ok((raw as usize).min(max)),
    }
}

fn window_days(report: &InsightsReport) -> f64 {
    report.window.map_or(0.0, |window| window.days())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capped_limit_is_a_ceiling_rather_than_an_error() {
        // A caller asking for more rows than the ceiling gets the ceiling, not
        // a refusal: the funnel is computed over every session either way, so
        // the limit only ever decides how much detail is printed.
        assert_eq!(bounded("--session-limit", None, 50, 500).ok(), Some(50));
        assert_eq!(bounded("--session-limit", Some(10), 50, 500).ok(), Some(10));
        assert_eq!(
            bounded("--session-limit", Some(10_000), 50, 500).ok(),
            Some(500)
        );
    }

    #[test]
    fn a_negative_limit_is_rejected_rather_than_silently_becoming_zero() {
        assert!(bounded("--session-limit", Some(-1), 50, 500).is_err());
    }

    #[test]
    fn an_unmeasured_duration_says_so_instead_of_printing_zero() {
        assert_eq!(duration(&DurationSummary::default()), "unmeasured");
    }

    #[test]
    fn a_duration_below_the_distribution_floor_says_how_many_samples_it_has() {
        let summary = DurationSummary::from_values(vec![1_000, 2_000]);
        let text = duration(&summary);
        assert!(text.contains("p50 unknown"), "{text}");
        assert!(text.contains("2 samples"), "{text}");
    }

    #[test]
    fn durations_render_at_the_scale_a_reader_expects() {
        assert_eq!(duration_ms(0), "0s");
        assert_eq!(duration_ms(45_000), "45s");
        assert_eq!(duration_ms(90_000), "1m30s");
        assert_eq!(duration_ms(7_200_000), "2h00m");
        assert_eq!(duration_ms(180_000_000), "2d02h");
    }

    #[test]
    fn the_idle_gap_appears_in_the_human_output() {
        // Without it, every active-time figure below is unreadable.
        let report = InsightsReport {
            schema_version: insights::INSIGHTS_SCHEMA_VERSION,
            idle_gap_ms: insights::IDLE_GAP_MS,
            window: None,
            observed_from_ms: None,
            observed_until_ms: None,
            coverage: Default::default(),
            funnel: Default::default(),
            outcomes: Default::default(),
            gates: Default::default(),
            coordination: Default::default(),
            operations: Default::default(),
            gates_by_name: Default::default(),
            sessions_total: 0,
            sessions_truncated: false,
            pull_requests_total: 0,
            pull_requests_truncated: false,
            sessions: Vec::new(),
            pull_requests: Vec::new(),
        };
        let text = render(&report);
        assert!(text.contains("15m"), "{text}");
    }

    #[test]
    fn a_report_with_no_window_explains_why_it_has_no_rates() {
        let report = InsightsReport {
            schema_version: insights::INSIGHTS_SCHEMA_VERSION,
            idle_gap_ms: insights::IDLE_GAP_MS,
            window: None,
            observed_from_ms: None,
            observed_until_ms: None,
            coverage: Default::default(),
            funnel: Default::default(),
            outcomes: Default::default(),
            gates: Default::default(),
            coordination: Default::default(),
            operations: Default::default(),
            gates_by_name: Default::default(),
            sessions_total: 0,
            sessions_truncated: false,
            pull_requests_total: 0,
            pull_requests_truncated: false,
            sessions: Vec::new(),
            pull_requests: Vec::new(),
        };
        assert!(render(&report).contains("no per-day rates"));
    }

    #[test]
    fn cached_gate_totals_sum_the_avoided_runs() {
        use crate::types::Event;
        let event = |kind: &str, payload: &str| Event {
            id: 1,
            schema_version: 1,
            ts: 0,
            kind: kind.into(),
            session_id: None,
            payload_json: Some(payload.into()),
        };
        let (count, saved) = cached_gate_totals(&[
            event("gate.cached", r#"{"saved_ms":1200}"#),
            event("gate.cached", r#"{"saved_ms":800}"#),
            event("gate.cached", "not json"),
            event("gate.pass", r#"{"saved_ms":9999}"#),
        ]);
        assert_eq!(count, 3);
        // The unparseable line counts as a hit with nothing known to have been
        // saved; the gate.pass is not a cache hit at all.
        assert_eq!(saved, 2_000);
    }
}
