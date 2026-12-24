//! Version-pinned schema and decision-input checks for Aexeo v1.

use super::{SubjectPrechecked, precheck_v1};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::OnceLock,
};

mod precheck;
mod unique_json;

pub use precheck::DecisionInputs;
pub use precheck::strict_precheck_v1;
pub use unique_json::parse_unique;

const CHANGE_SCHEMA: &str = include_str!("change.schema.json");

const VERDICT_SCHEMA: &str = include_str!("verdict.schema.json");

const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

static CHANGE_VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();

static VERDICT_VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();

fn validator(
    schema: &'static str,
    cell: &'static OnceLock<jsonschema::Validator>,
) -> &'static jsonschema::Validator {
    cell.get_or_init(|| {
        let value = serde_json::from_str(schema).expect("bundled schema must be valid JSON");
        jsonschema::options()
            .should_validate_formats(true)
            .build(&value)
            .expect("bundled schema must compile")
    })
}

/// Parse and validate a v1 change with the pinned schema.
/// Callers needing a closed profile must also reject unsupported fields.
pub fn parse_change(bytes: &[u8]) -> Result<serde_json::Value, &'static str> {
    let change = parse_unique(bytes)?;
    if !validator(CHANGE_SCHEMA, &CHANGE_VALIDATOR).is_valid(&change) {
        return Err("change schema invalid");
    }
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    fn fixture() -> (DecisionInputs, Vec<u8>, BTreeMap<String, Option<Vec<u8>>>) {
        let digest = format!("{:x}", Sha256::digest(b"hello"));
        let change = json!({"schema":"content-gate.change/v1","change_id":"c","created_at":"2026-01-01T00:00:00Z","origin":{"kind":"manual"},"base":{"kind":"opaque","revision":"r"},"entries":[{"entity_id":"a","operation":"update","media_type":"text/plain","after":{"sha256":digest,"inline":"hello"}}]});
        let verdict = json!({"schema":"content-gate.verdict/v1","status":"pass","subject":{"change_id":"c","base":{"kind":"opaque","revision":"r"},"entries":[{"entity_id":"a","sha256":digest}]},"validator":{"name":"aexeo","version":"1"},"evaluated_at":"2026-01-01T00:00:00Z","summary":{"checks":1,"passed":1,"failed":0,"not_checked":0,"blocking_failed":0,"blocking_not_checked":0},"checks":[{"id":"x","status":"passed","blocking":true}],"findings":[]});
        (
            DecisionInputs {
                change: serde_json::to_vec(&change).unwrap(),
                policy: b"policy".to_vec(),
                options: b"options".to_vec(),
                collection: None,
                external: None,
                additional: BTreeMap::new(),
            },
            serde_json::to_vec(&verdict).unwrap(),
            BTreeMap::from([("a".into(), Some(b"hello".to_vec()))]),
        )
    }
    fn copy(d: &DecisionInputs) -> DecisionInputs {
        DecisionInputs {
            change: d.change.clone(),
            policy: d.policy.clone(),
            options: d.options.clone(),
            collection: d.collection.clone(),
            external: d.external.clone(),
            additional: d.additional.clone(),
        }
    }
    #[test]
    fn rejects_invalid_change_nested_duplicates_and_truncation() {
        let (before, verdict, content) = fixture();
        let mut invalid = copy(&before);
        let mut value: Value = serde_json::from_slice(&invalid.change).unwrap();
        value["created_at"] = json!("not-a-date");
        invalid.change = serde_json::to_vec(&value).unwrap();
        assert!(
            strict_precheck_v1(&invalid, &invalid, &verdict, Some(0), false, &content).is_err()
        );
        let nested = String::from_utf8(verdict.clone()).unwrap().replace(
            "\"change_id\":\"c\"",
            "\"change_id\":\"c\",\"change_id\":\"c\"",
        );
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                nested.as_bytes(),
                Some(0),
                false,
                &content
            )
            .is_err()
        );
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                &verdict[..verdict.len() - 1],
                Some(0),
                false,
                &content
            )
            .is_err()
        );
        assert!(strict_precheck_v1(&before, &before, &verdict, Some(0), true, &content).is_err());
        assert!(strict_precheck_v1(&before, &before, &verdict, Some(2), false, &content).is_err());
    }
    #[test]
    fn rejects_ambiguous_check_and_finding_references() {
        let (before, bytes, content) = fixture();
        let mut verdict: Value = serde_json::from_slice(&bytes).unwrap();
        let check = verdict["checks"][0].clone();
        verdict["checks"].as_array_mut().unwrap().push(check);
        verdict["summary"]["checks"] = json!(2);
        verdict["summary"]["passed"] = json!(2);
        assert_eq!(
            strict_precheck_v1(
                &before,
                &before,
                verdict.to_string().as_bytes(),
                Some(0),
                false,
                &content
            ),
            Err("duplicate check ID")
        );
        verdict["checks"].as_array_mut().unwrap().pop();
        verdict["summary"]["checks"] = json!(1);
        verdict["summary"]["passed"] = json!(1);
        verdict["findings"] = json!([{ "rule_id": "r", "severity": "info", "message": "note", "check_id": "missing" }]);
        assert_eq!(
            strict_precheck_v1(
                &before,
                &before,
                verdict.to_string().as_bytes(),
                Some(0),
                false,
                &content
            ),
            Err("finding references unknown check")
        );
        verdict["findings"][0]["check_id"] = json!("x");
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                verdict.to_string().as_bytes(),
                Some(0),
                false,
                &content
            )
            .is_ok()
        );
        verdict["findings"][0]
            .as_object_mut()
            .unwrap()
            .remove("check_id");
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                verdict.to_string().as_bytes(),
                Some(0),
                false,
                &content
            )
            .is_ok()
        );
    }
    #[test]
    fn checks_documents_and_every_declared_input() {
        let (before, verdict, content) = fixture();
        let mut current = copy(&before);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_ok());
        current.policy.push(1);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_err());
        current = copy(&before);
        current.options.push(1);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_err());
        current = copy(&before);
        current.collection = Some(vec![]);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_err());
        current = copy(&before);
        current.external = Some(vec![]);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_err());
        current = copy(&before);
        current.additional.insert("other".into(), vec![]);
        assert!(strict_precheck_v1(&before, &current, &verdict, Some(0), false, &content).is_err());
        assert!(strict_precheck_v1(&before, &before, b"{", Some(0), false, &content).is_err());
        let s =
            String::from_utf8(verdict.clone())
                .unwrap()
                .replacen("{", "{\"status\":\"pass\",", 1);
        assert!(
            strict_precheck_v1(&before, &before, s.as_bytes(), Some(0), false, &content).is_err()
        );
        let mut v: Value = serde_json::from_slice(&verdict).unwrap();
        v["summary"]["blocking_failed"] = json!(1);
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                v.to_string().as_bytes(),
                Some(0),
                false,
                &content
            )
            .is_err()
        );
        v["summary"]["blocking_failed"] = json!(0);
        v["evaluated_at"] = json!("bad date");
        assert!(
            strict_precheck_v1(
                &before,
                &before,
                v.to_string().as_bytes(),
                Some(0),
                false,
                &content
            )
            .is_err()
        );
    }
}
