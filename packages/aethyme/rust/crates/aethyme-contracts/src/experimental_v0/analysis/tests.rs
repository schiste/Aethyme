//! Unit tests for envelope shapes the golden vectors do not carry.

use serde_json::json;

use super::*;

fn envelope(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut record = json!({
        "schema": ANALYSIS_RESULT_SCHEMA_NAME,
        "operation": "resolve_symbol",
        "subject": {"kind": "legacy_git_revision", "revision": "a".repeat(40)},
        "profile": {"kind": "legacy", "name": "engine/1"},
        "authority": ADVISORY_AUTHORITY,
    });
    edit(&mut record);
    serde_json::to_vec(&record).unwrap()
}

#[test]
fn field_specs_are_ungated() {
    let spec = field("subject", true, FieldKind::Opaque);
    assert_eq!(spec.name, "subject");
    assert!(spec.required);
    assert_eq!(spec.capability, None);
}

#[test]
fn describe_change_round_trips_with_its_base_subject() {
    let input = envelope(|record| {
        record["operation"] = json!("describe_change");
        record["base_subject"] = json!({"kind": "changed_paths", "digest": "b".repeat(64)});
    });
    let decoded = AnalysisEnvelope::from_record(&input).unwrap();
    assert_eq!(decoded.operation, Operation::DescribeChange);
    assert_eq!(decoded.operation.as_str(), "describe_change");
    assert_eq!(
        decoded.base_subject,
        Some(Subject::ChangedPaths("b".repeat(64)))
    );
    let (bytes, _) = decoded.to_record();
    assert_eq!(AnalysisEnvelope::from_record(&bytes).unwrap(), decoded);
}

#[test]
fn a_subject_or_profile_of_the_wrong_shape_is_malformed() {
    let malformed = |name: &str, value: serde_json::Value| {
        let input = envelope(|record| record[name] = value.clone());
        assert_eq!(
            AnalysisEnvelope::from_record(&input),
            Err(AnalysisError::Malformed { field: name.into() }),
            "{name}: {value}"
        );
    };
    malformed("subject", json!("HEAD"));
    malformed("subject", json!({"revision": "a".repeat(40)}));
    malformed("subject", json!({"kind": 1}));
    malformed(
        "profile",
        json!({"kind": "pinned", "id": "not-a-record-id"}),
    );
}

#[test]
fn only_an_analysis_profile_record_pins_a_profile() {
    let profile = json!({
        "schema": ANALYSIS_PROFILE_SCHEMA_NAME,
        "producer": "engine",
        "producer_version": "1",
        "schema_version": "1",
        "languages": ["rust"],
        "edge_kinds": ["calls"],
    });
    let decode = |input: &[u8], schema| Record::decode(input, &[schema]).unwrap();
    let profile = decode(
        &serde_json::to_vec(&profile).unwrap(),
        &ANALYSIS_PROFILE_SCHEMA,
    );
    assert_eq!(profile_id(&profile), Some(profile.id()));
    let result = decode(&envelope(|_| {}), &ANALYSIS_RESULT_SCHEMA);
    assert_eq!(profile_id(&result), None);
}
