//! Plain count statuses.

use super::*;

pub(super) fn verify_plain_count_statuses(
    policy: &Value,
    checks: &BTreeMap<&str, &Value>,
    after: &[Item],
    kind: &str,
    mismatch: &'static str,
    mut count: impl FnMut(&Value, &Item) -> Result<u64, &'static str>,
) -> Result<(), &'static str> {
    for gate in policy["gates"].as_array().ok_or("invalid gates")? {
        if gate["kind"] != kind {
            continue;
        }
        let gate_id = gate["id"].as_str().ok_or("invalid gate id")?;
        for item in after.iter().filter(|item| item.media_type == "text/plain") {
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
            let count = count(gate, item)?;
            let failed = gate["min"].as_u64().is_some_and(|min| count < min)
                || gate["max"].as_u64().is_some_and(|max| count > max);
            if status != if failed { "failed" } else { "passed" } {
                return Err(mismatch);
            }
        }
    }
    Ok(())
}

pub(super) fn verify_plain_word_count_statuses(
    policy: &Value,
    checks: &BTreeMap<&str, &Value>,
    after: &[Item],
    counts: &mut BTreeMap<String, u64>,
) -> Result<(), &'static str> {
    verify_plain_count_statuses(
        policy,
        checks,
        after,
        "word_count",
        "plain-text word count status differs from source",
        |_, item| {
            Ok(*counts.entry(item.entity_id.clone()).or_insert_with(|| {
                u64::try_from(item.source.split_whitespace().count()).unwrap_or(u64::MAX)
            }))
        },
    )
}

pub(super) fn verify_plain_character_count_statuses(
    policy: &Value,
    checks: &BTreeMap<&str, &Value>,
    after: &[Item],
    counts: &mut BTreeMap<(String, bool), u64>,
) -> Result<(), &'static str> {
    for gate in policy["gates"].as_array().ok_or("invalid gates")? {
        if gate["kind"] != "character_count" {
            continue;
        }
        let gate_id = gate["id"].as_str().ok_or("invalid gate id")?;
        let ignore = gate["ignore_whitespace"]
            .as_bool()
            .ok_or("invalid whitespace option")?;
        for item in after.iter().filter(|item| item.media_type == "text/plain") {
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
            let count = *counts
                .entry((item.entity_id.clone(), ignore))
                .or_insert_with(|| {
                    u64::try_from(
                        item.source
                            .chars()
                            .filter(|c| !ignore || !c.is_whitespace())
                            .count(),
                    )
                    .unwrap_or(u64::MAX)
                });
            let failed = gate["min"].as_u64().is_some_and(|min| count < min)
                || gate["max"].as_u64().is_some_and(|max| count > max);
            if status != if failed { "failed" } else { "passed" } {
                return Err("plain-text character count status differs from source");
            }
        }
    }
    Ok(())
}
