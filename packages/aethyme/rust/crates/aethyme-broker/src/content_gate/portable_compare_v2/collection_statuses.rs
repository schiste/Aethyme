//! Collection statuses and item gate kinds.

use super::*;

pub(super) fn verify_collection_statuses(
    policy: &Value,
    collection: &Value,
    checks: &BTreeMap<&str, &Value>,
) -> Result<(), &'static str> {
    let gates = policy["gates"].as_array().ok_or("invalid resolved gates")?;
    let items = collection["items"]
        .as_array()
        .ok_or("invalid collection items")?;
    let mut cache = BTreeMap::new();
    let mut work = 0usize;
    for gate in gates
        .iter()
        .filter(|gate| gate["kind"] == "unique_collection_metadata")
    {
        let field = gate["field"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or("invalid collection metadata fields")?;
        let group = match gate.get("group_by") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or("invalid collection metadata fields")?,
            ),
        };
        let id = gate["id"].as_str().ok_or("invalid gate id")?;
        let check_id = format!("collection:0::{id}");
        let check = checks
            .get(check_id.as_str())
            .ok_or("resolved policy check is missing")?;
        let status = check["status"].as_str().ok_or("invalid check status")?;
        if status == "not_checked" {
            continue;
        }
        let actual = match cache.entry((field, group)) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                work = work
                    .checked_add(items.len())
                    .ok_or("collection comparison work limit exceeded")?;
                if work > COLLECTION_MAX_WORK {
                    return Err("collection comparison work limit exceeded");
                }
                *entry.insert(collection_uniqueness_status(collection, field, group)?)
            }
        };
        if actual == "not_checked" {
            return Err("collection gate cannot assess incomplete observations");
        }
        if matches!(status, "passed" | "failed") && status != actual {
            return Err("collection uniqueness status differs from observations");
        }
    }
    Ok(())
}

// Keep this scope list aligned with the versioned Aexeo resolved-policy format.
// Understanding scope does not validate gate parameters or authenticate results.
pub(super) fn item_gate_kind(kind: &str) -> bool {
    matches!(
        kind,
        "editorial_pacing"
            | "literal_markdown_links"
            | "list_item_count"
            | "word_count"
            | "character_count"
            | "metadata_length"
            | "metadata_age"
            | "paragraph_count"
            | "paragraph_length"
            | "repeated_paragraph_openings"
            | "repeated_sentence_openings"
            | "sentence_opening_window"
            | "sentence_opening_terms"
            | "repeated_punctuation"
            | "trailing_ing_clause"
            | "similar_sentence_lengths"
            | "sentence_length_variance"
            | "prose_sentence_length_variance"
            | "inline_triple_candidates"
            | "duplicate_paragraphs"
            | "paragraph_character_length"
            | "link_count"
            | "link_destinations"
            | "link_reachability"
            | "sentence_length"
            | "sentence_character_length"
            | "repeated_terms"
            | "required_terms"
            | "forbidden_terms"
            | "required_metadata"
            | "required_headings"
            | "heading_length"
            | "heading_hierarchy"
            | "duplicate_headings"
            | "final_newline"
            | "evidence_anchors"
            | "structured_fact"
            | "evidence_review"
            | "evidence_review_age"
            | "custom"
            | "site_group"
            | "site_audit"
    )
}
