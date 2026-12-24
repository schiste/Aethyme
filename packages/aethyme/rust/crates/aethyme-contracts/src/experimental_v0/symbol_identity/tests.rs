//! Unit tests for the refusals the golden vectors do not carry.

use serde_json::json;

use super::*;

fn digest(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

/// serde_json keeps object keys sorted, which is canonical for ASCII keys.
fn bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn symbol_ref(scope: serde_json::Value) -> serde_json::Value {
    json!({
        "schema": SYMBOL_REF_SCHEMA_NAME,
        "project_id": "proj:aaaaaaaaaaaaaaaaaaaaaaaaaa",
        "clone_id": digest('1'),
        "scope": scope,
    })
}

fn refusal(record: &serde_json::Value) -> SymbolIdentityError {
    decode_symbol_identity_record(&bytes(record)).unwrap_err()
}

#[test]
fn field_specs_are_ungated() {
    let spec = field("scope", true, FieldKind::Opaque);
    assert_eq!(spec.name, "scope");
    assert!(spec.required);
    assert_eq!(spec.capability, None);
}

#[test]
fn every_error_has_its_stable_code() {
    assert_eq!(
        SymbolIdentityError::InvalidField("f").code(),
        "invalid_field"
    );
    assert_eq!(
        SymbolIdentityError::Record(RecordError::NotAnObject).code(),
        "not_an_object"
    );
}

#[test]
fn only_an_object_with_declared_members_is_a_symbol_record() {
    assert_eq!(
        refusal(&json!([])),
        SymbolIdentityError::InvalidField("record")
    );
    let mut extra = symbol_ref(json!({"kind": "engine_node", "node_id": "n"}));
    extra["surprise"] = json!(1);
    assert_eq!(
        refusal(&extra),
        SymbolIdentityError::InvalidField("unknown_record_field")
    );
}

#[test]
fn malformed_scopes_are_refused_by_the_member_at_fault() {
    let producer = |document: &str| {
        json!({
            "kind": "producer_local",
            "producer_namespace": "p",
            "document": document,
            "local_symbol": "s",
        })
    };
    let cases = [
        (json!("engine_node"), "scope"),
        (json!({"node_id": "n"}), "scope.kind"),
        (json!({"kind": "engine_node"}), "scope"),
        (json!({"kind": "engine_node", "other": "n"}), "scope"),
        (json!({"kind": "engine_node", "node_id": 1}), "node_id"),
        (json!({"kind": "engine_node", "node_id": ""}), "node_id"),
        (
            json!({"kind": "engine_node", "node_id": "n".repeat(MAX_SYMBOL_TEXT_BYTES + 1)}),
            "node_id",
        ),
        (json!({"kind": "producer_local"}), "scope"),
        (producer("../escape"), "scope.document"),
        (json!({"kind": "external_package"}), "scope"),
    ];
    for (scope, field) in cases {
        assert_eq!(
            refusal(&symbol_ref(scope.clone())),
            SymbolIdentityError::InvalidField(field),
            "{scope}"
        );
    }
}

#[test]
fn scope_kind_is_read_only_from_a_symbol_ref_with_a_string_kind() {
    let decode = |record: &serde_json::Value| {
        Record::decode(&bytes(record), &SYMBOL_IDENTITY_SCHEMAS).unwrap()
    };
    assert_eq!(symbol_scope_kind(&decode(&symbol_ref(json!(1)))), None);
    assert_eq!(symbol_scope_kind(&decode(&symbol_ref(json!({})))), None);
    assert_eq!(
        symbol_scope_kind(&decode(&symbol_ref(json!({"kind": 1})))),
        None
    );
    let observation = json!({
        "schema": OBSERVED_SYMBOL_REVISION_SCHEMA_NAME,
        "symbol_ref": digest('1'),
        "source_snapshot": digest('2'),
        "profile": digest('3'),
        "fact_revision": digest('4'),
        "origin_record": digest('5'),
    });
    assert_eq!(symbol_scope_kind(&decode(&observation)), None);
}

fn mapping_evidence() -> serde_json::Value {
    json!({
        "schema": EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME,
        "authority": SYMBOL_MAPPING_AUTHORITY,
        "association_record_id": digest('1'),
        "left_project_id": "proj:aaaaaaaaaaaaaaaaaaaaaaaaaa",
        "right_project_id": "proj:bbbbbbbbbbbbbbbbbbbbbbbbba",
        "left_clone_id": digest('2'),
        "right_clone_id": digest('3'),
        "left_source_snapshot": digest('4'),
        "right_source_snapshot": digest('5'),
        "profile": digest('6'),
        "left_symbol_ref": digest('7'),
        "right_symbol_ref": digest('8'),
        "left_observation": digest('9'),
        "right_observation": digest('a'),
        "left_origin": digest('b'),
        "right_origin": digest('c'),
    })
}

#[test]
fn mapping_evidence_needs_two_distinct_projects_and_the_advisory_authority() {
    assert!(decode_symbol_identity_record(&bytes(&mapping_evidence())).is_ok());
    let mut same_project = mapping_evidence();
    same_project["right_project_id"] = same_project["left_project_id"].clone();
    assert_eq!(
        refusal(&same_project),
        SymbolIdentityError::InvalidField("right_project_id")
    );
    let mut authority = mapping_evidence();
    authority["authority"] = json!("acceptance");
    assert_eq!(
        refusal(&authority),
        SymbolIdentityError::InvalidField("authority")
    );
}

/// The validator does not rely on the record having been decoded with this
/// module's schemas: a looser schema of the same name is still refused.
#[test]
fn validation_does_not_trust_a_looser_schema() {
    static LOOSE_CLAIM: RecordSchema = RecordSchema {
        name: SYMBOL_MAPPING_CLAIM_SCHEMA_NAME,
        fields: &[FieldSpec {
            name: "state",
            required: true,
            kind: FieldKind::State(&["accepted"]),
            capability: None,
        }],
        capabilities: &[],
    };
    static OTHER: RecordSchema = RecordSchema {
        name: "test.other/v0",
        fields: &[],
        capabilities: &[],
    };
    let validate = |record: serde_json::Value, schema: &'static RecordSchema| {
        validate_record(&Record::decode(&bytes(&record), &[schema]).unwrap())
    };
    let claim = |evidence: serde_json::Value, state: &str| {
        json!({
            "schema": SYMBOL_MAPPING_CLAIM_SCHEMA_NAME,
            "authority": SYMBOL_MAPPING_AUTHORITY,
            "binding": digest('1'),
            "left_observation": digest('2'),
            "right_observation": digest('3'),
            "evidence": evidence,
            "state": state,
        })
    };
    let two = json!([digest('4'), digest('5')]);
    for evidence in [json!("x"), json!([digest('4')]), json!([1, 2])] {
        assert_eq!(
            validate(claim(evidence, "proposed"), &LOOSE_CLAIM),
            Err(SymbolIdentityError::InvalidField("evidence"))
        );
    }
    assert_eq!(
        validate(claim(two, "accepted"), &LOOSE_CLAIM),
        Err(SymbolIdentityError::InvalidField("state"))
    );
    assert_eq!(
        validate(json!({"schema": "test.other/v0"}), &OTHER),
        Err(SymbolIdentityError::InvalidField("schema"))
    );
}

#[test]
fn mapping_evidence_needs_distinct_clones_and_origins() {
    for (left, right) in [
        ("left_clone_id", "right_clone_id"),
        ("left_origin", "right_origin"),
    ] {
        let mut record = mapping_evidence();
        record[right] = record[left].clone();
        assert_eq!(refusal(&record), SymbolIdentityError::InvalidField(right));
    }
}

#[test]
fn required_record_text_must_be_present_and_bounded() {
    for value in [
        json!(""),
        json!(1),
        json!("x".repeat(MAX_SYMBOL_TEXT_BYTES + 1)),
    ] {
        let mut record = mapping_evidence();
        record["authority"] = value.clone();
        let error = refusal(&record);
        let expected = if value.is_string() {
            "invalid_field"
        } else {
            "wrong_type"
        };
        assert_eq!(error.code(), expected, "{value}: {error}");
    }
}

#[test]
fn a_member_that_is_not_text_is_named() {
    let record = Record::decode(&bytes(&symbol_ref(json!({}))), &SYMBOL_IDENTITY_SCHEMAS).unwrap();
    assert_eq!(
        required_text(&record, "scope"),
        Err(SymbolIdentityError::InvalidField("scope"))
    );
}
