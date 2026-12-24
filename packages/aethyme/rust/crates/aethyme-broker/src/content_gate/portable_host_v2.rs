//! Independent, bounded checks of the supported host-adapter observations.
//! Observations remain assertions by the host, not proof of provenance or freshness.

use super::{Item, parse_unique};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[path = "portable_host_v2/annotations.rs"]
mod annotations;
#[path = "portable_host_v2/verify.rs"]
mod verify;

use annotations::validate_native_annotations;
pub(super) use verify::verify;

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
