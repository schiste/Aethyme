//! Verifying a portable host result.

use super::*;

/// Verify every supported checked gate against the exact bound host projection.
pub(in super::super) fn verify(
    policy: &Value,
    verdict: &Value,
    after: &[Item],
    checks: &BTreeMap<&str, &Value>,
) -> Result<bool, &'static str> {
    let host: Vec<_> = after
        .iter()
        .filter(|item| item.media_type == MEDIA)
        .collect();
    if host.is_empty() {
        return Ok(false);
    }
    let gates = policy["gates"].as_array().ok_or("invalid resolved gates")?;
    for gate in gates {
        valid_gate(gate)?;
    }
    // Index positions once so batches do not rescan every finding for every item.
    let mut unscoped_location = false;
    let mut located_entities = BTreeSet::new();
    for finding in verdict["findings"].as_array().ok_or("invalid findings")? {
        if finding
            .get("location")
            .is_some_and(|location| !location.is_null())
        {
            match finding.get("entity_id") {
                None | Some(Value::Null) => unscoped_location = true,
                Some(entity) => {
                    if let Some(entity) = entity.as_str() {
                        located_entities.insert(entity);
                    }
                }
            }
        }
    }
    let needs_words = gates.iter().any(|gate| gate["kind"] == "word_count");
    let needs_paragraph_words = gates.iter().any(|gate| gate["kind"] == "paragraph_length");
    let needs_paragraph_chars = gates
        .iter()
        .any(|gate| gate["kind"] == "paragraph_character_length");
    for item in host {
        let projection = parse_unique(item.source.as_bytes())?;
        fields(
            &projection,
            &["schema", "text"],
            &[
                "block_ends",
                "paragraphs",
                "headings",
                "heading_levels",
                "metadata",
                "observed_metadata_fields",
                "literal_text",
                "link_destinations",
                "lists",
                "native_source_map",
            ],
        )?;
        validate_metadata(&projection)?;
        if projection["schema"] != "aexeo.content-adapter/v1" {
            return Err("unsupported host projection");
        }
        let text = projection["text"].as_str().ok_or("host text unavailable")?;
        validate_native_annotations(&projection, text)?;
        let mut count = 0usize;
        let mut start = 0usize;
        if let Some(value) = projection.get("block_ends") {
            let ends = value.as_array().ok_or("invalid block boundaries")?;
            if ends.len() > LIMIT {
                return Err("host observation limit exceeded");
            }
            for (index, value) in ends.iter().enumerate() {
                let end = value
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or("invalid block boundary")?;
                if end > text.len() || !text.is_char_boundary(end) || (index > 0 && end <= start) {
                    return Err("invalid block boundary");
                }
                if needs_words {
                    count += text[start..end].split_whitespace().count();
                }
                start = end;
            }
        }
        if needs_words {
            count += text[start..].split_whitespace().count();
        }
        let paragraphs = projection
            .get("paragraphs")
            .map(|v| v.as_array().ok_or("invalid host paragraphs"))
            .transpose()?;
        let mut longest_words = 0usize;
        let mut longest_chars = 0usize;
        if let Some(paragraphs) = paragraphs {
            if paragraphs.len() > LIMIT {
                return Err("host observation limit exceeded");
            }
            let mut previous = 0usize;
            for paragraph in paragraphs {
                fields(paragraph, &["start", "end"], &["list_item"])?;
                let start = paragraph["start"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or("invalid host paragraph range")?;
                let end = paragraph["end"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or("invalid host paragraph range")?;
                if start < previous
                    || end <= start
                    || end > text.len()
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                    || paragraph
                        .get("list_item")
                        .is_some_and(|v| !v.is_null() && !v.is_boolean())
                {
                    return Err("invalid host paragraph range");
                }
                let paragraph_text = &text[start..end];
                if needs_paragraph_words {
                    longest_words = longest_words.max(paragraph_text.split_whitespace().count());
                }
                if needs_paragraph_chars {
                    longest_chars = longest_chars.max(paragraph_text.chars().count());
                }
                previous = end;
            }
        }
        let headings = projection
            .get("headings")
            .map(|value| -> Result<Vec<&str>, &'static str> {
                let values = value.as_array().ok_or("invalid host headings")?;
                if values.len() > LIMIT {
                    return Err("host observation limit exceeded");
                }
                values
                    .iter()
                    .map(|v| v.as_str().ok_or("invalid host heading"))
                    .collect()
            })
            .transpose()?;
        let heading_set = headings
            .as_ref()
            .map(|values| values.iter().copied().collect::<BTreeSet<_>>());
        let levels = projection
            .get("heading_levels")
            .map(|value| -> Result<Vec<u64>, &'static str> {
                let values = value.as_array().ok_or("invalid host heading levels")?;
                if headings.as_ref().is_none_or(|h| h.len() != values.len()) {
                    return Err("invalid host heading levels");
                }
                values
                    .iter()
                    .map(|v| {
                        v.as_u64()
                            .filter(|n| (1..=6).contains(n))
                            .ok_or("invalid host heading level")
                    })
                    .collect()
            })
            .transpose()?;
        if unscoped_location || located_entities.contains(item.entity_id.as_str()) {
            return Err("host finding cannot claim a source position");
        }
        let mut character_counts = [None, None];
        for gate in gates {
            let kind = gate["kind"].as_str().ok_or("invalid host gate kind")?;
            let id = gate["id"].as_str().ok_or("invalid host gate id")?;
            let check_id = format!("gate:{}:{}:{id}", item.entity_id.len(), item.entity_id);
            let status = checks
                .get(check_id.as_str())
                .and_then(|check| check["status"].as_str())
                .ok_or("host check missing")?;
            if status == "not_checked" {
                continue;
            }
            let failed = match kind {
                "word_count" | "character_count" | "paragraph_count" => {
                    let amount = match kind {
                        "word_count" => count,
                        "character_count" => {
                            let ignore = gate["ignore_whitespace"] == true;
                            *character_counts[usize::from(ignore)].get_or_insert_with(|| {
                                text.chars()
                                    .filter(|c| !ignore || !c.is_whitespace())
                                    .count()
                            })
                        }
                        _ => paragraphs.ok_or("host paragraphs unavailable")?.len(),
                    } as u64;
                    gate["min"].as_u64().is_some_and(|v| amount < v)
                        || gate["max"].as_u64().is_some_and(|v| amount > v)
                }
                "paragraph_length" | "paragraph_character_length" => {
                    paragraphs.ok_or("host paragraphs unavailable")?;
                    let (length, key) = if kind == "paragraph_length" {
                        (longest_words, "max_words")
                    } else {
                        (longest_chars, "max_chars")
                    };
                    (length as u64) > gate[key].as_u64().ok_or("invalid host gate limit")?
                }
                "required_headings" => {
                    let observed = heading_set.as_ref().ok_or("host headings unavailable")?;
                    gate["headings"]
                        .as_array()
                        .ok_or("invalid required headings")?
                        .iter()
                        .any(|heading| !observed.contains(heading.as_str().unwrap_or_default()))
                }
                "heading_length" => headings
                    .as_ref()
                    .ok_or("host headings unavailable")?
                    .iter()
                    .any(|heading| {
                        heading.trim().chars().count() as u64
                            > gate["max_chars"].as_u64().unwrap_or(0)
                    }),
                "duplicate_headings" => {
                    let actual = headings.as_ref().ok_or("host headings unavailable")?;
                    let case_sensitive = gate["case_sensitive"]
                        .as_bool()
                        .ok_or("invalid duplicate headings case policy")?;
                    let mut seen = BTreeSet::new();
                    let mut duplicate = false;
                    for heading in actual {
                        let trimmed = heading.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if !case_sensitive && !trimmed.is_ascii() {
                            return Err(
                                "non-ASCII case-insensitive headings are not independently supported",
                            );
                        }
                        let key = if case_sensitive {
                            trimmed.to_owned()
                        } else {
                            trimmed.to_ascii_lowercase()
                        };
                        if !seen.insert(key) {
                            duplicate = true;
                            break;
                        }
                    }
                    duplicate
                }
                "heading_hierarchy" => {
                    headings.as_ref().ok_or("host headings unavailable")?;
                    let mut previous = gate["initial_level"].as_u64();
                    levels
                        .as_ref()
                        .ok_or("host heading levels unavailable")?
                        .iter()
                        .any(|level| {
                            let skipped = previous.is_some_and(|prior| *level > prior + 1);
                            previous = Some(*level);
                            skipped
                        })
                }
                _ => return Err("unsupported host gate"),
            };
            if status != if failed { "failed" } else { "passed" } {
                return Err("host status differs from observations");
            }
        }
    }
    Ok(true)
}
