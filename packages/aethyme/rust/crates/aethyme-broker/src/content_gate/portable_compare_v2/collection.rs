//! Validating collections and their uniqueness.

use super::*;

// Match the host projection to the reconstructed inventory and changed
// metadata. Text extraction remains a host assertion, not an observed fact.
pub(super) fn validate_collection(
    bytes: &[u8],
    candidate: &Snapshot,
    change: &Value,
) -> Result<Value, &'static str> {
    let collection = parse_unique(bytes)?;
    closed(&collection, &["change_id", "items", "complete"])?;
    if collection["change_id"] != change["change_id"] {
        return Err("collection change differs");
    }
    let complete = collection["complete"]
        .as_bool()
        .ok_or("invalid collection completeness")?;
    let items = collection["items"]
        .as_array()
        .ok_or("invalid collection items")?;
    if items.len() > 100_000 {
        return Err("collection exceeds item limit");
    }
    let candidate_ids: BTreeSet<_> = candidate
        .items
        .iter()
        .map(|i| i.entity_id.as_str())
        .collect();
    let mut by_id = BTreeMap::new();
    for item in items {
        closed(
            item,
            &[
                "id",
                "text",
                "source_text",
                "headings",
                "metadata",
                "evidence_sources",
            ],
        )?;
        let id = item["id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("invalid collection identity")?;
        if !candidate_ids.contains(id) || by_id.insert(id, item).is_some() {
            return Err("collection identities differ");
        }
        for key in ["text", "source_text"] {
            if item
                .get(key)
                .is_some_and(|v| !v.is_null() && !v.is_string())
            {
                return Err("invalid collection text");
            }
        }
        if item.get("headings").is_some_and(|v| {
            !v.is_null()
                && v.as_array()
                    .is_none_or(|a| a.iter().any(|x| !x.is_string()))
        }) {
            return Err("invalid collection headings");
        }
        for key in ["metadata", "evidence_sources"] {
            if item.get(key).is_some_and(|v| {
                !v.is_null()
                    && v.as_object()
                        .is_none_or(|m| m.values().any(|x| !x.is_string()))
            }) {
                return Err("invalid collection metadata");
            }
        }
    }
    if complete && by_id.len() != candidate_ids.len() {
        return Err("complete collection identities differ");
    }
    for entry in change["entries"].as_array().ok_or("invalid entries")? {
        if entry["operation"] != "delete" {
            let item = by_id
                .get(entry["entity_id"].as_str().ok_or("invalid entity")?)
                .ok_or("changed collection item unavailable")?;
            let metadata = |v: &Value| v.get("metadata").filter(|v| !v.is_null()).cloned();
            if metadata(item) != metadata(entry) {
                return Err("collection changed metadata differs");
            }
        }
    }
    Ok(collection)
}

// Limits mirror the versioned Aexeo evaluator. The comparator adds a
// separate aggregate bound on work over distinct field/group pairs.
const COLLECTION_MAX_KEYS: usize = 10_000;

const COLLECTION_MAX_KEY_BYTES: usize = 4 * 1024 * 1024;

const COLLECTION_MAX_VALUE_BYTES: usize = 16 * 1024;

pub(super) const COLLECTION_MAX_WORK: usize = 1_000_000;

pub(super) fn collection_uniqueness_status(
    collection: &Value,
    field: &str,
    group: Option<&str>,
) -> Result<&'static str, &'static str> {
    if collection["complete"].as_bool() != Some(true) {
        return Ok("not_checked");
    }
    let items = collection["items"]
        .as_array()
        .ok_or("invalid collection items")?;
    let mut seen = BTreeSet::new();
    let mut key_bytes = 0usize;
    let mut duplicate = false;
    for item in items {
        let metadata = &item["metadata"];
        let Some(value) = metadata
            .get(field)
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
        else {
            return Ok("not_checked");
        };
        let category = match group {
            Some(name) => match metadata
                .get(name)
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
            {
                Some(value) => Some(value),
                None => return Ok("not_checked"),
            },
            None => None,
        };
        let category_bytes = category.map_or(0, str::len);
        if value.len() > COLLECTION_MAX_VALUE_BYTES || category_bytes > COLLECTION_MAX_VALUE_BYTES {
            return Ok("not_checked");
        }
        let key = (category, value);
        if seen.contains(&key) {
            duplicate = true;
        } else {
            key_bytes += value.len() + category_bytes;
            if seen.len() >= COLLECTION_MAX_KEYS || key_bytes > COLLECTION_MAX_KEY_BYTES {
                return Ok("not_checked");
            }
            seen.insert(key);
        }
    }
    Ok(if duplicate { "failed" } else { "passed" })
}
