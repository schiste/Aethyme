//! Candidate evidence and capabilities.

use super::*;

// Sources and links are host assertions, not authenticated facts.
pub(super) fn candidate_evidence(
    bytes: &[u8],
    change: &Value,
    options: &[u8],
) -> Result<(Option<Value>, Option<Value>), &'static str> {
    let artifact = parse_unique(bytes)?;
    if artifact.get("schema").and_then(Value::as_str)
        != Some("aexeo.candidate-external-evidence/v1")
    {
        validate_link_evidence(bytes, change)?;
        return Ok((None, Some(artifact)));
    }
    closed(&artifact, &["schema", "sources", "links"])?;
    if artifact.as_object().is_none_or(|map| map.len() != 3) {
        return Err("invalid candidate evidence artifact");
    }
    let sources = artifact["sources"]
        .as_object()
        .ok_or("invalid evidence source map")?;
    let entities: BTreeSet<_> = change["entries"]
        .as_array()
        .ok_or("invalid entries")?
        .iter()
        .filter(|entry| entry.get("after").is_some_and(|value| !value.is_null()))
        .map(|entry| entry["entity_id"].as_str().ok_or("invalid entity"))
        .collect::<Result<_, _>>()?;
    if sources.len() != entities.len() || sources.keys().any(|key| !entities.contains(key.as_str()))
    {
        return Err("evidence inventory must match proposed entity identities");
    }
    let options = parse_unique(options)?;
    let max_entry = options["max_entry_bytes"]
        .as_u64()
        .ok_or("invalid evidence limits")?;
    let max_total = options["max_total_bytes"]
        .as_u64()
        .ok_or("invalid evidence limits")?;
    let mut total = 0u64;
    for (entity, values) in sources {
        total = total
            .checked_add(entity.len() as u64)
            .ok_or("evidence inventory exceeds byte limit")?;
        for (name, content) in values.as_object().ok_or("invalid evidence source map")? {
            let content = content.as_str().ok_or("invalid evidence source")?;
            if name.is_empty() || content.len() as u64 > max_entry {
                return Err("invalid evidence source or byte limit");
            }
            total = total
                .checked_add(name.len() as u64)
                .and_then(|value| value.checked_add(content.len() as u64))
                .ok_or("evidence inventory exceeds byte limit")?;
        }
        if total > max_total {
            return Err("evidence inventory exceeds byte limit");
        }
    }
    let links = (!artifact["links"].is_null()).then(|| artifact["links"].clone());
    if let Some(links) = &links {
        let encoded = serde_json::to_vec(links).map_err(|_| "invalid link observations")?;
        validate_link_evidence(&encoded, change)?;
    }
    Ok((Some(artifact["sources"].clone()), links))
}

#[cfg(test)]
pub(super) fn evidence_capabilities(
    policy: &Value,
    change: &Value,
    checks: &BTreeMap<&str, &Value>,
    sources: Option<&Value>,
    links: Option<&Value>,
) -> Result<(), &'static str> {
    evidence_capabilities_with_mode(policy, change, checks, sources, links, false)
}

pub(super) fn evidence_capabilities_with_mode(
    policy: &Value,
    change: &Value,
    checks: &BTreeMap<&str, &Value>,
    sources: Option<&Value>,
    links: Option<&Value>,
    plain_text_paragraphs: bool,
) -> Result<(), &'static str> {
    let entries = change["entries"].as_array().ok_or("invalid entries")?;
    let gates = policy["gates"].as_array().ok_or("invalid gates")?;
    for gate in gates {
        let kind = gate["kind"].as_str().ok_or("invalid gate kind")?;
        // Plain-text paragraph detection does not establish which paragraphs are lists.
        // Validate this option even when no item check is available.
        let excludes_lists =
            if matches!(kind, "similar_sentence_lengths" | "sentence_opening_window") {
                match gate.get("exclude_list_paragraphs") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return Err("invalid list exclusion option"),
                }
            } else {
                false
            };
        for entry in entries
            .iter()
            .filter(|entry| entry.get("after").is_some_and(|v| !v.is_null()))
        {
            let entity = entry["entity_id"].as_str().ok_or("invalid entity")?;
            let id = gate["id"].as_str().ok_or("invalid gate id")?;
            let check_id = format!("gate:{}:{entity}:{id}", entity.len());
            let Some(check) = checks.get(check_id.as_str()) else {
                continue;
            };
            let available = sources
                .and_then(|items| items.get(entity))
                .and_then(Value::as_object);
            let has = |field: &str| {
                gate[field]
                    .as_str()
                    .is_some_and(|key| available.is_some_and(|m| m.contains_key(key)))
            };
            let missing = match kind {
                "editorial_pacing" | "evidence_anchors" | "structured_fact" => !has("source"),
                "evidence_review" | "evidence_review_age" => !has("source") || !has("review"),
                "link_reachability" => links.and_then(|v| v["entries"].get(entity)).is_none(),
                "literal_markdown_links" => entry["media_type"] != "text/html",
                "paragraph_count"
                | "paragraph_length"
                | "paragraph_character_length"
                | "repeated_paragraph_openings"
                | "repeated_sentence_openings"
                | "sentence_opening_window"
                | "sentence_opening_terms"
                | "repeated_punctuation"
                | "trailing_ing_clause"
                | "similar_sentence_lengths"
                | "sentence_length_variance"
                | "inline_triple_candidates"
                | "duplicate_paragraphs" => {
                    entry["media_type"] == "text/plain"
                        && (!plain_text_paragraphs || excludes_lists)
                }
                "sentence_length" | "sentence_character_length" => {
                    gate["paragraphs_only"] == true
                        && entry["media_type"] == "text/plain"
                        && !plain_text_paragraphs
                }
                "required_metadata" | "metadata_length" | "metadata_age" => {
                    entry.get("metadata").is_none_or(Value::is_null)
                }
                "list_item_count"
                | "link_count"
                | "link_destinations"
                | "required_headings"
                | "heading_length"
                | "heading_hierarchy"
                | "duplicate_headings"
                | "prose_sentence_length_variance" => entry["media_type"] == "text/plain",
                _ => false,
            };
            if missing && check["status"] != "not_checked" {
                return Err("candidate gate cannot execute without required evidence");
            }
            if kind == "link_reachability"
                && let Some(item) = links.and_then(|v| v["entries"].get(entity))
            {
                let observations = item["observations"]
                    .as_array()
                    .ok_or("invalid link observations")?;
                if (observations.iter().any(|v| v == "not_checked")
                    && check["status"] != "not_checked")
                    || (observations.iter().any(|v| v == "not_found")
                        && check["status"] == "passed")
                {
                    return Err("link reachability status contradicts its observations");
                }
            }
        }
    }
    Ok(())
}
