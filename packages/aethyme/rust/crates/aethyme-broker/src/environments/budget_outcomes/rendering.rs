//! The title and body of an outcome report.

use super::{ActionKind, OutcomeAction};
use crate::environments::budgets::MetricReport;

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"))
}

fn unit(report: &MetricReport) -> &'static str {
    if report.unit == "seconds" { "s" } else { "MiB" }
}

/// The issue title and body for an action: the metric's numbers, and how to
/// look again. Bounded and free of anything but the report.
pub fn render(action: &OutcomeAction) -> (String, String) {
    let r = &action.report;
    let title = match action.kind {
        ActionKind::Upsert if action.reason == "failure_rate" => {
            format!("Environment budget: {} fails too often", r.metric)
        }
        _ => format!(
            "Environment budget over: {} (p50 {}{} > {}{})",
            r.metric,
            number(r.p50),
            unit(r),
            r.budget.unwrap_or_default(),
            unit(r)
        ),
    };
    let trend = r
        .trend
        .as_ref()
        .map(|t| format!("{:+.1}% ({} → {})", t.change_pct, t.older_p50, t.newer_p50))
        .unwrap_or_else(|| "-".into());
    let lead = match action.kind {
        ActionKind::Upsert => format!(
            "`{}` breached its declared budget ({}) for {} consecutive evaluation window(s).",
            r.metric, action.reason, action.consecutive
        ),
        ActionKind::Resolve => format!("`{}` is back within its declared budget.", r.metric),
    };
    let body = format!(
        "{lead}\n\n| metric | status | budget | count | failures | p50 | p95 | latest | trend |\n|---|---|---|---|---|---|---|---|---|\n| `{}` | {} | {}{} | {} | {} | {} | {} | {} | {} |\n\nRecorded by Aethyme on the host that runs these environments. Look again with `aethyme env budgets`; propose budget changes with `aethyme env calibrate`.\n",
        r.metric,
        r.status,
        r.budget.unwrap_or_default(),
        unit(r),
        r.count,
        r.failures,
        number(r.p50),
        number(r.p95),
        number(r.latest),
        trend,
    );
    (title, body)
}
