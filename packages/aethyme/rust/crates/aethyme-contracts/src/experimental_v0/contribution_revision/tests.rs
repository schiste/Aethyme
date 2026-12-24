//! Unit tests for the refusals of `from_record` and the source-change rules.

use serde_json::{Value as Json, json};

use super::*;

fn digest(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

fn file_id(digit: char) -> String {
    format!("file:{}", digest(digit))
}

fn state(path_hex: &str, id: char) -> Json {
    json!({
        "path_hex": path_hex,
        "mode": "100644",
        "content_sha256": "3".repeat(64),
        "file_id": file_id(id),
    })
}

fn change(relation: &str, before: Option<Json>, after: Option<Json>) -> Json {
    let mut change = json!({
        "relation": relation,
        "derived_from": [],
        "possible_sources": [],
    });
    if let Some(before) = before {
        change["before"] = before;
    }
    if let Some(after) = after {
        change["after"] = after;
    }
    change
}

fn record(edit: impl FnOnce(&mut Json)) -> Vec<u8> {
    let mut record = json!({
        "schema": CONTRIBUTION_REVISION_SCHEMA_NAME,
        "project_id": "proj:aaaaaaaaaaaaaaaaaaaaaaaaaa",
        "contribution_id": "contrib:bbbbbbbbbbbbbbbbbbbbbbbbbe",
        "capture_record_id": digest('1'),
        "base": digest('2'),
        "result": digest('2'),
        "source_changes": [],
        "depends_on": [],
    });
    edit(&mut record);
    // serde_json sorts keys, which is canonical for these ASCII documents.
    serde_json::to_vec(&record).unwrap()
}

fn code_of(input: &[u8]) -> String {
    let error = ContributionRevision::from_record(input).unwrap_err();
    format!("{error:?}")
}

fn refused(edit: impl FnOnce(&mut Json), variant: &str) {
    let rendered = code_of(&record(edit));
    assert!(rendered.starts_with(variant), "{variant}: {rendered}");
}

#[test]
fn field_specs_are_ungated() {
    let spec = field("brief_record_id", false, FieldKind::String);
    assert_eq!(spec.name, "brief_record_id");
    assert!(!spec.required);
    assert_eq!(spec.capability, None);
}

#[test]
fn a_well_formed_record_decodes_and_reencodes_to_the_same_bytes() {
    let input = record(|_| {});
    let (revision, id) = ContributionRevision::from_record(&input).unwrap();
    assert_eq!(revision.to_record(), (input, id));
}

#[test]
fn malformed_records_are_refused_by_kind() {
    assert!(code_of(b"[]").starts_with("NotAnObject"));
    assert!(code_of(&vec![b' '; MAX_CONTRIBUTION_REVISION_BYTES + 1]).starts_with("TooLarge"));
    refused(
        |r| r["source_changes"] = json!("x"),
        "WrongFieldType(\"source_changes\")",
    );
    refused(
        |r| r["brief_record_id"] = json!(digest('4')),
        "IncompleteBriefReference",
    );
    refused(
        |r| r["depends_on"] = json!([digest('5'), digest('4')]),
        "NonCanonicalRecord",
    );
    refused(|r| r["source_changes"] = json!([1]), "InvalidSourceChange");
}

#[test]
fn source_changes_follow_the_shape_of_their_relation() {
    let new = |after: Json| change("new", None, Some(after));
    let cases = [
        json!({"surprise": 1}),
        change("teleported", None, Some(state("61", '1'))),
        change("same_path", Some(state("61", '1')), Some(state("62", '1'))),
        new(json!("x")),
        new({
            let mut after = state("61", '1');
            after["surprise"] = json!(1);
            after
        }),
        new({
            let mut after = state("61", '1');
            after["mode"] = json!("040000");
            after
        }),
        new({
            let mut after = state("61", '1');
            after["content_sha256"] = json!("33");
            after
        }),
        new({
            let mut after = state("61", '1');
            after["path_hex"] = json!("zz");
            after
        }),
        new({
            let mut after = state("61", '1');
            after["mode"] = json!(1);
            after
        }),
        json!({"relation": "removed", "possible_sources": []}),
        {
            let mut change = new(state("61", '1'));
            change["derived_from"] = json!([1]);
            change
        },
    ];
    for case in cases {
        let edited = case.clone();
        let rendered = code_of(&record(|r| r["source_changes"] = json!([edited])));
        assert!(
            rendered.starts_with("InvalidSourceChange"),
            "{case}: {rendered}"
        );
    }
}

#[test]
fn a_copy_names_exactly_one_other_source_and_changes_stay_in_path_order() {
    let copy = |sources: Json| {
        let mut change = change("explicit_copy", None, Some(state("62", '2')));
        change["derived_from"] = sources;
        change
    };
    let good = copy(json!([file_id('1')]));
    assert!(
        ContributionRevision::from_record(&record(|r| { r["source_changes"] = json!([good]) }))
            .is_ok()
    );
    for sources in [
        json!([]),
        json!([file_id('2')]),
        json!([file_id('1'), file_id('3')]),
    ] {
        let bad = copy(sources);
        refused(
            |r| r["source_changes"] = json!([bad]),
            "InvalidSourceChange",
        );
    }
    let first = change("new", None, Some(state("62", '1')));
    let second = change("new", None, Some(state("61", '2')));
    refused(
        |r| r["source_changes"] = json!([first, second]),
        "NonCanonicalChangeOrder",
    );
}

#[test]
fn constructor_bounds_counts_and_refuses_repeated_dependencies() {
    let (revision, _) = ContributionRevision::from_record(&record(|_| {})).unwrap();
    let build = |changes: Vec<Value>, depends_on: Vec<RecordId>| {
        ContributionRevision::new(
            revision.project_id.clone(),
            revision.contribution_id.clone(),
            revision.capture_record_id.clone(),
            revision.base.clone(),
            revision.result.clone(),
            changes,
            None,
            depends_on,
        )
    };
    let id = RecordId::parse(&digest('4')).unwrap();
    assert!(matches!(
        build(vec![Value::Bool(true); MAX_REVISION_CHANGES + 1], Vec::new()),
        Err(ContributionRevisionError::TooManyChanges(count)) if count == MAX_REVISION_CHANGES + 1
    ));
    assert!(matches!(
        build(Vec::new(), vec![id.clone(); MAX_REVISION_ARRAY_ENTRIES + 1]),
        Err(ContributionRevisionError::TooManyDependencies(_))
    ));
    assert!(matches!(
        build(Vec::new(), vec![id.clone(), id]),
        Err(ContributionRevisionError::DuplicateDependency)
    ));
}

#[test]
fn borrowed_helpers_enforce_their_own_bounds_and_types() {
    let id = RecordId::parse(&digest('4')).unwrap();
    let ids = vec![id.clone(), id.clone()];
    // ["<71 bytes>","<71 bytes>"]
    assert_eq!(bounded_record_id_array_size(&ids, 149), Some(149));
    assert_eq!(bounded_record_id_array_size(&ids, 148), None);
    let many = vec![id; MAX_REVISION_ARRAY_ENTRIES + 1];
    assert_eq!(bounded_record_id_array_size(&many, usize::MAX), None);

    let references = vec![Value::Bool(true); MAX_REVISION_ARRAY_ENTRIES + 1];
    let object = Object::new(vec![
        ("derived_from".into(), Value::Array(references)),
        ("number".into(), Value::Integer(1)),
    ])
    .unwrap();
    assert!(matches!(
        object_ids(&object, "derived_from"),
        Err(ContributionRevisionError::TooManyReferences(_))
    ));
    assert!(object_ids(&object, "number").is_err());
    assert!(object_string(&object, "number").is_err());
    assert_eq!(contribution_base32_value(b'_'), None);

    let input = record(|r| r["source_changes"] = json!("x"));
    let decoded = Record::decode(&input, &[&CONTRIBUTION_REVISION_SCHEMA]).unwrap();
    assert!(matches!(
        required_string(&decoded, "absent"),
        Err(ContributionRevisionError::WrongFieldType("absent"))
    ));
    assert!(matches!(
        optional_string(&decoded, "depends_on"),
        Err(ContributionRevisionError::WrongFieldType("depends_on"))
    ));
}

#[test]
fn every_relation_has_one_accepted_shape() {
    let with = |mut change: Json, key: &str, ids: Json| {
        change[key] = ids;
        change
    };
    let changes = json!([
        change("same_path", Some(state("61", '1')), Some(state("61", '1'))),
        change(
            "explicit_rename",
            Some(state("62", '2')),
            Some(state("63", '2'))
        ),
        with(
            change("explicit_split", None, Some(state("64", '3'))),
            "derived_from",
            json!([file_id('4')]),
        ),
        change("removed", Some(state("65", '5')), None),
        with(
            change("uncertain_rename", None, Some(state("66", '6'))),
            "possible_sources",
            json!([file_id('7')]),
        ),
    ]);
    let input = record(|r| r["source_changes"] = changes);
    let (revision, _) = ContributionRevision::from_record(&input).unwrap();
    assert_eq!(revision.source_changes().len(), 5);
}

#[test]
fn accessors_return_the_recorded_bindings() {
    let input = record(|r| {
        r["brief_record_id"] = json!(digest('4'));
        r["brief_object_sha256"] = json!("5".repeat(64));
        r["depends_on"] = json!([digest('6')]);
    });
    let (revision, _) = ContributionRevision::from_record(&input).unwrap();
    assert_eq!(
        revision.project_id().as_str(),
        "proj:aaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(
        revision.contribution_id().to_string(),
        "contrib:bbbbbbbbbbbbbbbbbbbbbbbbbe"
    );
    assert_eq!(revision.capture_record_id().as_str(), digest('1'));
    assert_eq!(revision.base().as_str(), digest('2'));
    assert_eq!(revision.result().as_str(), digest('2'));
    assert!(revision.source_changes().is_empty());
    assert_eq!(revision.brief().unwrap().object_sha256, "5".repeat(64));
    assert_eq!(revision.depends_on()[0].as_str(), digest('6'));
}

#[test]
fn an_unknown_member_or_contribution_id_is_refused() {
    refused(|r| r["surprise"] = json!(1), "UnknownField");
    assert!(matches!(
        ContributionId::parse("contrib:x"),
        Err(ContributionRevisionError::InvalidContributionId(id)) if id == "contrib:x"
    ));
}
