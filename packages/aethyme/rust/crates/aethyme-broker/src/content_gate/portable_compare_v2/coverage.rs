//! Policy coverage and link evidence.

use super::*;

pub(super) fn policy_coverage(
    policy: &Value,
    change: &Value,
    has_collection: bool,
    checks: &BTreeMap<&str, &Value>,
) -> Result<(usize, usize), &'static str> {
    closed(policy, &["version", "name", "gates"])?;
    if policy["version"].as_u64() != Some(1) || policy["name"].as_str().is_none_or(str::is_empty) {
        return Err("unsupported resolved policy");
    }
    let gates = policy["gates"].as_array().ok_or("invalid resolved gates")?;
    if gates.is_empty() {
        return Err("empty resolved policy");
    }
    let entries = change["entries"].as_array().ok_or("invalid entries")?;
    let entities: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.get("after").is_some_and(|v| !v.is_null()))
        .map(|entry| entry["entity_id"].as_str().ok_or("invalid entity"))
        .collect::<Result<_, _>>()?;
    let unsupported_item_media = entries.iter().any(|entry| {
        entry.get("after").is_some_and(|v| !v.is_null())
            && !matches!(
                entry["media_type"].as_str(),
                Some("text/plain" | "text/markdown" | "text/html")
            )
    });
    let mut ids = BTreeSet::new();
    let mut expected = 0usize;
    for gate in gates {
        let id = gate["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("invalid gate id")?;
        let kind = gate["kind"].as_str().ok_or("invalid gate kind")?;
        let blocking = gate["blocking"].as_bool().ok_or("invalid gate blocking")?;
        if !ids.insert(id) || (!item_gate_kind(kind) && kind != "unique_collection_metadata") {
            return Err("unsupported resolved gate");
        }
        if kind == "final_newline" {
            closed(gate, &["kind", "id", "severity", "blocking"])?;
            if !matches!(gate["severity"].as_str(), Some("warning" | "error")) {
                return Err("invalid resolved final newline gate");
            }
        }
        let collection = has_collection && kind == "unique_collection_metadata";
        if !collection && unsupported_item_media {
            return Err("item media type is not supported by this evaluator");
        }
        let candidates = if collection { 1 } else { entities.len() };
        expected = expected
            .checked_add(candidates)
            .ok_or("policy coverage exceeds limit")?;
        if expected > checks.len() {
            return Err("resolved policy check is missing");
        }
        if collection {
            let check_id = format!("collection:0::{id}");
            if checks
                .get(check_id.as_str())
                .is_none_or(|c| c["blocking"].as_bool() != Some(blocking))
            {
                return Err("resolved policy check is missing or has inconsistent blocking");
            }
        } else {
            for entity in &entities {
                let check_id = format!("gate:{}:{entity}:{id}", entity.len());
                let check = checks
                    .get(check_id.as_str())
                    .filter(|c| c["blocking"].as_bool() == Some(blocking))
                    .ok_or("resolved policy check is missing or has inconsistent blocking")?;
                if kind == "unique_collection_metadata"
                    && !has_collection
                    && check["status"] != "not_checked"
                {
                    return Err(
                        "candidate evaluator cannot execute collection gate without a collection",
                    );
                }
                if matches!(kind, "custom" | "site_group" | "site_audit")
                    && check["status"] != "not_checked"
                {
                    return Err("candidate evaluator cannot execute site or custom gates");
                }
            }
        }
    }
    if expected != checks.len() {
        return Err("unexpected check outside resolved policy");
    }
    Ok((gates.len(), expected))
}

// Validate the supported snapshot shape, but do not claim to authenticate the
// host's observations or independently re-extract destinations from prose.
pub(super) fn validate_link_evidence(bytes: &[u8], change: &Value) -> Result<(), &'static str> {
    let snapshot = parse_unique(bytes)?;
    closed(&snapshot, &["version", "change_id", "entries"])?;
    if snapshot.as_object().is_none_or(|m| m.len() != 3)
        || snapshot["version"].as_u64() != Some(1)
        || snapshot["change_id"] != change["change_id"]
    {
        return Err("invalid link observation snapshot");
    }
    let entries = snapshot["entries"]
        .as_object()
        .ok_or("invalid link observation snapshot")?;
    let change_entries: BTreeMap<_, _> = change["entries"]
        .as_array()
        .ok_or("invalid change entries")?
        .iter()
        .map(|entry| {
            entry["entity_id"]
                .as_str()
                .map(|id| (id, entry))
                .ok_or("invalid entity")
        })
        .collect::<Result<_, _>>()?;
    for (id, item) in entries {
        closed(
            item,
            &["version", "source_sha256", "destinations", "observations"],
        )?;
        let entry = change_entries
            .get(id.as_str())
            .ok_or("invalid link observation snapshot entry")?;
        let destinations = item["destinations"]
            .as_array()
            .ok_or("invalid link observation snapshot entry")?;
        let observations = item["observations"]
            .as_array()
            .ok_or("invalid link observation snapshot entry")?;
        if item.as_object().is_none_or(|m| m.len() != 4)
            || item["version"].as_u64() != Some(1)
            || entry.get("after").is_none_or(Value::is_null)
            || !matches!(
                entry["media_type"].as_str(),
                Some("text/markdown" | "text/html")
            )
            || item["source_sha256"] != entry["after"]["sha256"]
            || destinations.len() != observations.len()
            || destinations.iter().any(|v| !v.is_string())
            || observations.iter().any(|v| {
                !matches!(
                    v.as_str(),
                    Some("reachable" | "not_found" | "not_checked" | "not_applicable")
                )
            })
        {
            return Err("invalid link observation snapshot entry");
        }
    }
    Ok(())
}
