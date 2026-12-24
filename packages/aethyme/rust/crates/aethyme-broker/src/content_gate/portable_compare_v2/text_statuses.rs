//! Final newline and paragraph statuses.

use super::*;

// Final-newline checks inspect the exact source bytes, so no rich-text
// projection or additional host capability is required.
pub(super) fn verify_final_newline_statuses(
    policy: &Value,
    checks: &BTreeMap<&str, &Value>,
    after: &[Item],
) -> Result<(), &'static str> {
    let _span = crate::phase_telemetry::span("content_gate_v2_final_newline_check");
    for gate in policy["gates"].as_array().ok_or("invalid gates")? {
        if gate["kind"] != "final_newline" {
            continue;
        }
        let gate_id = gate["id"].as_str().ok_or("invalid gate id")?;
        for item in after.iter().filter(|item| {
            matches!(
                item.media_type.as_str(),
                "text/plain" | "text/markdown" | "text/html"
            )
        }) {
            let id = format!(
                "gate:{}:{}:{}",
                item.entity_id.len(),
                item.entity_id,
                gate_id
            );
            let check = checks
                .get(id.as_str())
                .ok_or("resolved policy check is missing")?;
            let status = check["status"].as_str().ok_or("invalid check status")?;
            if !matches!(status, "passed" | "failed") {
                continue;
            }
            let expected = if item.source.is_empty() || item.source.ends_with('\n') {
                "passed"
            } else {
                "failed"
            };
            if status != expected {
                return Err("final newline status differs from source");
            }
        }
    }
    Ok(())
}

pub(super) fn plain_text_paragraph_count(source: &str) -> Result<u64, &'static str> {
    let mut count = 0;
    let mut inside = false;
    for line in source.split_inclusive('\n') {
        let blank = line.trim_end_matches(['\r', '\n']).trim().is_empty();
        if !blank && !inside {
            count += 1;
            if count > 100_000 {
                return Err("plain-text paragraph count exceeds evaluator limit");
            }
        }
        inside = !blank;
    }
    Ok(count)
}

pub(super) fn verify_plain_paragraph_count_statuses(
    policy: &Value,
    checks: &BTreeMap<&str, &Value>,
    after: &[Item],
    counts: &mut BTreeMap<String, u64>,
) -> Result<(), &'static str> {
    verify_plain_count_statuses(
        policy,
        checks,
        after,
        "paragraph_count",
        "plain-text paragraph count status differs from source",
        |_, item| {
            if let Some(count) = counts.get(&item.entity_id) {
                return Ok(*count);
            }
            let count = plain_text_paragraph_count(&item.source)?;
            counts.insert(item.entity_id.clone(), count);
            Ok(count)
        },
    )
}
