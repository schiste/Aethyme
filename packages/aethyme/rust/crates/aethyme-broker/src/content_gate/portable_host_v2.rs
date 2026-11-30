//! Independent, bounded checks of the supported host-adapter observations.
//! Observations remain assertions by the host, not proof of provenance or freshness.
use super::{Item, parse_unique};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MEDIA: &str = "application/vnd.aexeo.content-adapter+json";
const LIMIT: usize = 100_000;

fn fields(value: &Value, required: &[&str], optional: &[&str]) -> Result<(), &'static str> {
    let object = value.as_object().ok_or("expected host object")?;
    if required.iter().any(|key| !object.contains_key(*key))
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err("unsupported host fields");
    }
    Ok(())
}

fn valid_gate(gate: &Value) -> Result<&str, &'static str> {
    let kind = gate["kind"].as_str().ok_or("invalid host gate kind")?;
    let extra: &[&str] = match kind {
        "word_count" | "paragraph_count" => &["min", "max"],
        "character_count" => &["min", "max", "ignore_whitespace"],
        "paragraph_length" => &["max_words"],
        "paragraph_character_length" | "heading_length" => &["max_chars"],
        "required_headings" => &["headings"],
        "heading_hierarchy" => &["initial_level"],
        "duplicate_headings" => &["case_sensitive"],
        _ => return Err("host adapter portable verification does not support this gate"),
    };
    let mut required = vec!["kind", "id", "severity", "blocking"];
    required.extend_from_slice(extra);
    fields(gate, &required, &[])?;
    if gate["id"].as_str().is_none_or(str::is_empty)
        || !matches!(gate["severity"].as_str(), Some("warning" | "error"))
        || !gate["blocking"].is_boolean()
    {
        return Err("invalid host gate fields");
    }
    match kind {
        "word_count" | "character_count" | "paragraph_count" => {
            let bound = |value: &Value| -> Result<Option<u64>, &'static str> {
                if value.is_null() {
                    Ok(None)
                } else {
                    value.as_u64().map(Some).ok_or("invalid host gate bound")
                }
            };
            let min = bound(&gate["min"])?;
            let max = bound(&gate["max"])?;
            if (min.is_none() && max.is_none())
                || matches!((min, max), (Some(a), Some(b)) if a > b)
                || (kind == "character_count" && !gate["ignore_whitespace"].is_boolean())
            {
                return Err("invalid host gate bounds");
            }
        }
        "paragraph_length" | "paragraph_character_length" | "heading_length" => {
            let key = if kind == "paragraph_length" {
                "max_words"
            } else {
                "max_chars"
            };
            if gate[key].as_u64().is_none_or(|v| v == 0) {
                return Err("invalid host gate limit");
            }
        }
        "required_headings" => {
            let headings = gate["headings"]
                .as_array()
                .ok_or("invalid required headings")?;
            if headings.is_empty()
                || headings
                    .iter()
                    .any(|value| value.as_str().is_none_or(|s| s.trim().is_empty()))
            {
                return Err("invalid required headings");
            }
        }
        "duplicate_headings" => {
            if !gate["case_sensitive"].is_boolean() {
                return Err("invalid duplicate headings case policy");
            }
        }
        "heading_hierarchy" => {
            let initial = &gate["initial_level"];
            if !initial.is_null() && initial.as_u64().is_none_or(|v| !(1..=6).contains(&v)) {
                return Err("invalid initial heading level");
            }
        }
        _ => unreachable!(),
    }
    Ok(kind)
}

// These host assertions are not evidence of provenance or checked metadata gates.
// Validate their bounded shape even when the selected text gates ignore them.
fn validate_metadata(projection: &Value) -> Result<(), &'static str> {
    let metadata = match projection.get("metadata") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let values = value.as_object().ok_or("invalid host metadata")?;
            if values.len() > LIMIT || values.values().any(|value| !value.is_string()) {
                return Err("invalid host metadata");
            }
            Some(values)
        }
    };
    if let Some(observed) = projection
        .get("observed_metadata_fields")
        .filter(|v| !v.is_null())
    {
        let metadata = metadata.ok_or("invalid host metadata coverage")?;
        let values = observed
            .as_array()
            .ok_or("invalid host metadata coverage")?;
        if values.len() > LIMIT {
            return Err("invalid host metadata coverage");
        }
        let mut fields = BTreeSet::new();
        for value in values {
            let field = value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("invalid host metadata coverage")?;
            if !fields.insert(field) {
                return Err("invalid host metadata coverage");
            }
        }
        if metadata.keys().any(|key| !fields.contains(key.as_str())) {
            return Err("invalid host metadata coverage");
        }
    }
    Ok(())
}

// These annotations are host assertions. Validate bounds and shape without
// asserting their correspondence to the original CMS or authorizing publication.
fn validate_native_annotations(projection: &Value, text: &str) -> Result<(), &'static str> {
    if projection
        .get("literal_text")
        .is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return Err("invalid host literal text");
    }
    let mut counts = [None; 3];
    for (slot, key) in [(0, "headings"), (1, "link_destinations"), (2, "lists")] {
        if let Some(value) = projection.get(key).filter(|v| !v.is_null()) {
            let values = value.as_array().ok_or("invalid host observations")?;
            if values.len() > LIMIT {
                return Err("host observation limit exceeded");
            }
            if key == "link_destinations" && values.iter().any(|v| !v.is_string()) {
                return Err("invalid host links");
            }
            if key == "lists" {
                for list in values {
                    fields(list, &["item_count", "depth"], &[])?;
                    for field in ["item_count", "depth"] {
                        list[field]
                            .as_u64()
                            .and_then(|v| usize::try_from(v).ok())
                            .ok_or("invalid host list")?;
                    }
                }
            }
            counts[slot] = Some(values.len());
        }
    }
    let Some(native) = projection.get("native_source_map").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    fields(
        native,
        &["spans"],
        &["heading_paths", "link_paths", "list_paths"],
    )?;
    let valid_path = |value: &Value| -> bool {
        value.as_array().is_some_and(|parts| {
            !parts.is_empty()
                && parts.len() <= 32
                && parts.iter().all(|part| {
                    part.as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 256)
                        || part.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
                })
        })
    };
    for (key, count) in [
        ("heading_paths", counts[0]),
        ("link_paths", counts[1]),
        ("list_paths", counts[2]),
    ] {
        if let Some(value) = native.get(key).filter(|v| !v.is_null()) {
            let paths = value.as_array().ok_or("invalid native paths")?;
            if paths.len() > LIMIT
                || Some(paths.len()) != count
                || paths
                    .iter()
                    .any(|path| !path.is_null() && !valid_path(path))
            {
                return Err("invalid native paths");
            }
        }
    }
    let spans = native["spans"].as_array().ok_or("invalid native spans")?;
    if spans.len() > LIMIT {
        return Err("native span limit exceeded");
    }
    let mut previous_end = 0usize;
    for span in spans {
        fields(span, &["start", "end", "path"], &["utf16_start"])?;
        let start = span["start"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid native span")?;
        let end = span["end"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("invalid native span")?;
        if start < previous_end || end <= start || !valid_path(&span["path"]) {
            return Err("invalid native span");
        }
        let segment = text.get(start..end).ok_or("invalid native span range")?;
        let offset = match span.get("utf16_start") {
            None => 0,
            Some(v) => v.as_u64().ok_or("invalid native UTF-16 offset")?,
        };
        if offset
            .checked_add(segment.encode_utf16().count() as u64)
            .is_none_or(|end| end > 9_007_199_254_740_991)
        {
            return Err("invalid native UTF-16 offset");
        }
        previous_end = end;
    }
    Ok(())
}

/// Verify every supported checked gate against the exact bound host projection.
pub(super) fn verify(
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(projection: Value) -> Item {
        Item {
            entity_id: "article".into(),
            public_path: "/article".into(),
            media_type: MEDIA.into(),
            revision: None,
            sha256: "a".repeat(64),
            source: projection.to_string(),
            links: None,
        }
    }
    fn policy() -> Value {
        json!({"gates": [
            {"kind":"word_count", "id":"words", "severity":"warning", "blocking":true, "min":2, "max":2},
            {"kind":"paragraph_count", "id":"paragraphs", "severity":"warning", "blocking":false, "min":1, "max":1},
            {"kind":"paragraph_length", "id":"length", "severity":"warning", "blocking":false, "max_words":2},
            {"kind":"required_headings", "id":"heading", "severity":"warning", "blocking":false, "headings":["Titre"]},
            {"kind":"heading_hierarchy", "id":"hierarchy", "severity":"warning", "blocking":false, "initial_level":1}
        ]})
    }
    fn projection() -> Value {
        json!({"schema":"aexeo.content-adapter/v1", "text":"é foo", "paragraphs":[{"start":0,"end":6}], "headings":["Titre"], "heading_levels":[2]})
    }
    fn run(
        policy: &Value,
        projection: Value,
        status: &str,
        findings: Value,
    ) -> Result<bool, &'static str> {
        let check = json!({"status":status});
        let mut checks = BTreeMap::new();
        for id in ["words", "paragraphs", "length", "heading", "hierarchy"] {
            checks.insert(
                match id {
                    "words" => "gate:7:article:words",
                    "paragraphs" => "gate:7:article:paragraphs",
                    "length" => "gate:7:article:length",
                    "heading" => "gate:7:article:heading",
                    _ => "gate:7:article:hierarchy",
                },
                &check,
            );
        }
        verify(
            policy,
            &json!({"findings":findings}),
            &[item(projection)],
            &checks,
        )
    }
    #[test]
    fn emdash_citation_projection_is_accepted_but_invalid_annotations_are_not() {
        let original: Value =
            serde_json::from_str(include_str!("emdash-citation-projection.json")).unwrap();
        let gate = json!({"gates":[{"kind":"word_count", "id":"words", "severity":"warning", "blocking":true, "min":2, "max":2}]});
        assert_eq!(run(&gate, original.clone(), "passed", json!([])), Ok(true));
        assert!(run(&gate, original.clone(), "failed", json!([])).is_err());
        for (field, value) in [
            ("literal_text", json!(2)),
            ("link_destinations", json!([3])),
            ("lists", json!([{"item_count":true,"depth":0}])),
            (
                "native_source_map",
                json!({"spans":[{"start":1,"end":2,"path":["x"]}]}),
            ),
            ("native_source_map", json!({"spans":[],"link_paths":[]})),
            (
                "native_source_map",
                json!({"spans":[{"start":0,"end":2,"path":[true]}]}),
            ),
            (
                "native_source_map",
                json!({"spans":[{"start":0,"end":2,"path":["x"],"utf16_start":9007199254740991u64}]}),
            ),
        ] {
            let mut invalid = original.clone();
            invalid[field] = value;
            assert!(run(&gate, invalid, "passed", json!([])).is_err(), "{field}");
        }
    }

    #[test]
    fn host_metadata_is_bounded_and_consistent_but_not_verified_as_a_gate() {
        for (metadata, observed) in [
            (json!({"title":"Example"}), json!(["title", "description"])),
            (json!({}), json!([])),
            (json!({"title":"Example"}), Value::Null),
            (Value::Null, Value::Null),
        ] {
            let mut p = projection();
            p["metadata"] = metadata;
            p["observed_metadata_fields"] = observed;
            assert_eq!(run(&policy(), p, "passed", json!([])), Ok(true));
        }
        for (metadata, observed) in [
            (json!({"title":"Example"}), json!([])),
            (json!({}), json!(["title", "title"])),
            (json!({}), json!([" "])),
            (json!({"title":2}), Value::Null),
            (Value::Null, json!([])),
            (json!([]), Value::Null),
        ] {
            let mut p = projection();
            p["metadata"] = metadata;
            p["observed_metadata_fields"] = observed;
            assert!(run(&policy(), p, "passed", json!([])).is_err());
        }
        let mut p = projection();
        p["metadata"] = json!({});
        p["observed_metadata_fields"] =
            json!((0..=LIMIT).map(|i| format!("field{i}")).collect::<Vec<_>>());
        assert!(run(&policy(), p, "passed", json!([])).is_err());
        let mut p = projection();
        p["metadata"] = json!(
            (0..=LIMIT)
                .map(|i| (format!("field{i}"), "value"))
                .collect::<BTreeMap<_, _>>()
        );
        assert!(run(&policy(), p, "passed", json!([])).is_err());
        let mut unsupported = policy();
        unsupported["gates"].as_array_mut().unwrap().push(json!({
            "kind":"required_metadata", "id":"metadata", "severity":"warning",
            "blocking":false, "fields":["title"]
        }));
        assert!(run(&unsupported, projection(), "passed", json!([])).is_err());
    }

    #[test]
    fn duplicate_headings_require_observed_consistent_status_and_valid_policy() {
        let mut policy = json!({"gates":[{"kind":"duplicate_headings","id":"dup","severity":"warning","blocking":false,"case_sensitive":false}]});
        let mut projection = json!({"schema":"aexeo.content-adapter/v1","text":"", "headings":[" Alpha ","", "alpha"]});
        let evaluate = |policy: &Value, projection: &Value, status: &str| {
            let check = json!({"status":status});
            let checks = BTreeMap::from([("gate:7:article:dup", &check)]);
            verify(
                policy,
                &json!({"findings":[]}),
                &[item(projection.clone())],
                &checks,
            )
        };
        assert_eq!(evaluate(&policy, &projection, "failed"), Ok(true));
        assert!(evaluate(&policy, &projection, "passed").is_err());
        policy["gates"][0]["case_sensitive"] = json!(true);
        assert_eq!(evaluate(&policy, &projection, "passed"), Ok(true));
        projection["headings"] = json!(["é", "é"]);
        assert_eq!(evaluate(&policy, &projection, "failed"), Ok(true));
        policy["gates"][0]["case_sensitive"] = json!(false);
        assert!(evaluate(&policy, &projection, "failed").is_err());
        projection.as_object_mut().unwrap().remove("headings");
        assert!(evaluate(&policy, &projection, "passed").is_err());
        assert_eq!(evaluate(&policy, &projection, "not_checked"), Ok(true));
        policy["gates"][0]["case_sensitive"] = json!("false");
        assert!(evaluate(&policy, &projection, "not_checked").is_err());
    }

    #[test]
    fn checks_composed_host_gates_and_rejects_forged_status() {
        assert_eq!(run(&policy(), projection(), "passed", json!([])), Ok(true));
        assert!(run(&policy(), projection(), "failed", json!([])).is_err());
        let mut p = projection();
        p["paragraphs"][0]["end"] = json!(1); // inside a UTF-8 character
        assert!(run(&policy(), p, "passed", json!([])).is_err());
    }
    #[test]
    fn missing_observations_are_not_empty_and_untrusted_locations_are_rejected() {
        let mut p = projection();
        p.as_object_mut().unwrap().remove("paragraphs");
        assert!(run(&policy(), p.clone(), "passed", json!([])).is_err());
        assert_eq!(run(&policy(), p, "not_checked", json!([])), Ok(true));
        assert!(
            run(
                &policy(),
                projection(),
                "passed",
                json!([{"entity_id":"article", "location":{"line":1}}])
            )
            .is_err()
        );
    }
    #[test]
    fn host_location_index_respects_entity_scope() {
        for finding in [
            json!({"entity_id":"article", "location":{"line":1}}),
            json!({"entity_id":null, "location":{"line":1}}),
            json!({"location":{"line":1}}),
        ] {
            assert!(run(&policy(), projection(), "passed", json!([finding])).is_err());
        }
        for finding in [
            json!({"entity_id":"other", "location":{"line":1}}),
            json!({"entity_id":"article", "location":null}),
        ] {
            assert_eq!(
                run(&policy(), projection(), "passed", json!([finding])),
                Ok(true)
            );
        }
    }
    #[test]
    fn each_composed_status_is_checked_independently() {
        let mut p = policy();
        p["gates"].as_array_mut().unwrap().extend([
            json!({"kind":"character_count", "id":"chars", "severity":"warning", "blocking":false, "min":4, "max":4, "ignore_whitespace":true}),
            json!({"kind":"paragraph_character_length", "id":"paragraph_chars", "severity":"warning", "blocking":false, "max_chars":5}),
            json!({"kind":"heading_length", "id":"heading_chars", "severity":"warning", "blocking":false, "max_chars":5}),
        ]);
        let names = [
            "words",
            "paragraphs",
            "length",
            "heading",
            "hierarchy",
            "chars",
            "paragraph_chars",
            "heading_chars",
        ];
        for wrong in 0..names.len() {
            let values: Vec<_> = names
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    (
                        format!("gate:7:article:{name}"),
                        json!({"status": if index == wrong {"failed"} else {"passed"}}),
                    )
                })
                .collect();
            let checks: BTreeMap<_, _> = values
                .iter()
                .map(|(id, check)| (id.as_str(), check))
                .collect();
            assert!(
                verify(&p, &json!({"findings":[]}), &[item(projection())], &checks).is_err(),
                "forged {}",
                names[wrong]
            );
        }
    }

    #[test]
    fn malformed_gate_is_rejected_even_when_not_checked() {
        let mut p = policy();
        p["gates"][2]["max_words"] = json!(0);
        assert!(run(&p, projection(), "not_checked", json!([])).is_err());
        p["gates"][2]["kind"] = json!("custom");
        assert!(run(&p, projection(), "not_checked", json!([])).is_err());
    }
}
