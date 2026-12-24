//! Check runs and which of them failed.

use super::*;

pub(super) fn check_runs(value: &Value) -> Vec<PrCheckRun> {
    value
        .get("statusCheckRollup")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| {
            let context = item.get("context").unwrap_or(item);
            PrCheckRun {
                name: str_value(item, "name")
                    .or_else(|| str_value(context, "name"))
                    .or_else(|| str_value(context, "context"))
                    .unwrap_or("-")
                    .to_string(),
                workflow: str_value(item, "workflowName")
                    .or_else(|| str_value(context, "workflowName"))
                    .map(str::to_string),
                status: str_value(item, "status")
                    .or_else(|| str_value(context, "state"))
                    .map(str::to_string),
                conclusion: str_value(item, "conclusion")
                    .or_else(|| str_value(context, "conclusion"))
                    .map(str::to_string),
                details_url: str_value(item, "detailsUrl")
                    .or_else(|| str_value(context, "detailsUrl"))
                    .or_else(|| str_value(context, "targetUrl"))
                    .map(str::to_string),
            }
        })
        .collect()
}

pub(super) fn check_is_failing(check: &PrCheckRun) -> bool {
    let status = check.status.as_deref().unwrap_or("").to_ascii_uppercase();
    let conclusion = check
        .conclusion
        .as_deref()
        .unwrap_or("")
        .to_ascii_uppercase();
    if !conclusion.is_empty() {
        return !matches!(conclusion.as_str(), "SUCCESS" | "SKIPPED" | "NEUTRAL");
    }
    matches!(
        status.as_str(),
        "ERROR" | "FAILURE" | "FAILED" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
    )
}
