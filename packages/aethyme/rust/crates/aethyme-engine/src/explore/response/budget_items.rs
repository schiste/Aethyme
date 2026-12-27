//! Substring tests used to shape a response.

use super::*;

pub(in crate::explore) fn budget_answer_item(
    item: &mut AnswerItem,
    report: &mut OutputBudgetReport,
) {
    budget_evidence_value(&mut item.evidence, None, report);
}

pub(in crate::explore) fn budget_evidence_value(
    value: &mut serde_json::Value,
    key: Option<&str>,
    report: &mut OutputBudgetReport,
) {
    match value {
        serde_json::Value::Array(items) => {
            let max = match key {
                Some("ranking_signals") => AGENT_OUTPUT_MAX_RANKING_SIGNALS,
                Some("matched_terms") => AGENT_OUTPUT_MAX_MATCHED_TERMS,
                Some("matched_queries") => AGENT_OUTPUT_MAX_MATCHED_QUERIES,
                Some("symbols") => AGENT_OUTPUT_MAX_SYMBOLS,
                Some("line_refs") => AGENT_OUTPUT_MAX_LINE_REFS,
                _ => AGENT_OUTPUT_MAX_EVIDENCE_ARRAY_ITEMS,
            };
            cap_vec(items, max, report);
            for item in items {
                budget_evidence_value(item, None, report);
            }
        }
        serde_json::Value::Object(map) => {
            for (child_key, child_value) in map {
                budget_evidence_value(child_value, Some(child_key.as_str()), report);
            }
        }
        _ => {}
    }
}

/// Set `output_chars_estimate` to the byte length of the pretty-printed
/// response *including the estimate itself*. The first pass measures with
/// the previous value in place, so it can be off by the number of digits
/// that change; iterating until the value is stable makes it exact (two or
/// three passes: the length changes by at most a digit).
pub(in crate::explore) fn response_with_output_estimate(
    mut response: ExploreResponse,
) -> ExploreResponse {
    response.output_chars_estimate = 0;
    for _ in 0..4 {
        let measured = serde_json::to_string_pretty(&response)
            .map(|json| json.len())
            .unwrap_or(0);
        if measured == response.output_chars_estimate {
            break;
        }
        response.output_chars_estimate = measured;
    }
    response
}
