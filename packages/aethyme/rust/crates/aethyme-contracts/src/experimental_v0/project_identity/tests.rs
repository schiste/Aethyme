//! Unit tests for descriptor decoding, the descriptor invariants, file
//! operations and proposal conflicts.

use serde_json::{Value as Json, json};

use super::*;

const COMMIT: &str = "1111111111111111111111111111111111111111";

fn project() -> ProjectId {
    ProjectId::parse("proj:aaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap()
}

fn snapshot(files: &[(&str, &str)]) -> SourceSnapshot {
    SourceSnapshot::new(files.iter().map(|(path, content)| {
        SourceEntry::from_content(
            path.as_bytes().to_vec(),
            EntryKind::Regular,
            content.as_bytes(),
        )
    }))
    .unwrap()
}

fn descriptor(files: &[(&str, &str)]) -> ProjectDescriptor {
    ProjectDescriptor::from_snapshot(project(), COMMIT, &snapshot(files)).unwrap()
}

/// A two-file descriptor record, edited and re-serialized (serde_json sorts
/// keys, which is canonical here).
fn decode_edited(edit: impl FnOnce(&mut Json)) -> ProjectIdentityError {
    let (bytes, _) = descriptor(&[("a", "1"), ("b", "2")]).to_record();
    let mut record: Json = serde_json::from_slice(&bytes).unwrap();
    edit(&mut record);
    ProjectDescriptor::from_record(&serde_json::to_vec(&record).unwrap()).unwrap_err()
}

#[test]
fn field_specs_are_required_and_ungated() {
    let spec = field("files", FieldKind::Opaque);
    assert_eq!(spec.name, "files");
    assert!(spec.required);
    assert_eq!(spec.capability, None);
}

#[test]
fn identities_parse_only_their_canonical_form_and_print_it() {
    assert_eq!(
        FileId::parse("sha256:x"),
        Err(ProjectIdentityError::InvalidFileId("sha256:x".into()))
    );
    let text = format!("file:sha256:{}", "a".repeat(64));
    assert_eq!(FileId::parse(&text).unwrap().to_string(), text);
    assert_eq!(base32_value(b'1'), None);
    assert_eq!(IdentityRelation::ExplicitCopy.as_str(), "explicit_copy");
    assert_eq!(IdentityRelation::ExplicitSplit.as_str(), "explicit_split");
}

#[test]
fn descriptor_records_are_refused_by_the_rule_they_break() {
    use ProjectIdentityError as E;
    assert_eq!(ProjectDescriptor::from_record(b"[]"), Err(E::NotAnObject));
    let too_long = vec![b' '; MAX_DESCRIPTOR_BYTES + 1];
    assert_eq!(
        ProjectDescriptor::from_record(&too_long),
        Err(E::DescriptorTooLarge {
            bytes: too_long.len()
        })
    );
    assert_eq!(
        decode_edited(|r| r["surprise"] = json!(1)),
        E::UnknownField("surprise".into())
    );
    assert_eq!(
        decode_edited(|r| r["visibility_boundary"] = json!("public")),
        E::InvalidDescriptorBoundary
    );
    assert_eq!(
        decode_edited(|r| r["files"] = json!("none")),
        E::WrongFieldType("files")
    );
    assert_eq!(
        decode_edited(|r| r["files"] = json!([1])),
        E::WrongFileEntry
    );
    assert_eq!(
        decode_edited(|r| r["files"][0]["surprise"] = json!(1)),
        E::UnknownFileField("surprise".into())
    );
    assert_eq!(
        decode_edited(|r| r["files"][0]["path_hex"] = json!("ZZ")),
        E::InvalidFileEntry("path_hex must be lowercase hex".into())
    );
    assert_eq!(
        decode_edited(|r| r["files"][0]["mode"] = json!(1)),
        E::InvalidFileEntry("field mode must be a string".into())
    );
    assert_eq!(
        decode_edited(|r| r["files"][0]["content_sha256"] = json!("zz")),
        E::InvalidFileEntry("content_sha256 must be lowercase hex".into())
    );
    assert_eq!(
        decode_edited(|r| r["files"][0]["content_sha256"] = json!("00")),
        E::InvalidFileEntry("content digest must be 32 bytes".into())
    );
    assert_eq!(
        decode_edited(|r| r["files"].as_array_mut().unwrap().reverse()),
        E::NonCanonicalFileOrder
    );
}

#[test]
fn validation_rechecks_every_invariant_of_a_descriptor() {
    let good = descriptor(&[("a", "1")]);

    let mut many = good.clone();
    many.files = vec![good.files[0].clone(); MAX_DESCRIPTOR_FILES + 1];
    assert_eq!(
        many.validate(),
        Err(ProjectIdentityError::TooManyFiles {
            count: MAX_DESCRIPTOR_FILES + 1
        })
    );

    let mut large = good.clone();
    large.files[0].path = vec![b'a'; MAX_DESCRIPTOR_BYTES];
    assert!(matches!(
        large.validate(),
        Err(ProjectIdentityError::DescriptorTooLarge { .. })
    ));

    let mut content = good.clone();
    content.files[0].content_sha256 = [0; 32];
    assert!(matches!(
        content.validate(),
        Err(ProjectIdentityError::AnchorSnapshotMismatch { .. })
    ));

    let mut id = good.clone();
    id.files[0].file_id = FileId::parse(&format!("file:sha256:{}", "0".repeat(64))).unwrap();
    assert!(matches!(
        id.validate(),
        Err(ProjectIdentityError::InvalidFileEntry(_))
    ));
}

#[test]
fn an_anchor_must_match_both_the_commit_and_the_source() {
    let good = descriptor(&[("a", "1")]);
    let source = snapshot(&[("a", "1")]);
    assert_eq!(good.validate_anchor(COMMIT, &source), Ok(()));
    let other_commit = "2".repeat(40);
    assert_eq!(
        good.validate_anchor(&other_commit, &source),
        Err(ProjectIdentityError::AnchorCommitMismatch {
            expected: COMMIT.into(),
            actual: other_commit.clone()
        })
    );
    let changed = snapshot(&[("a", "2")]);
    assert_eq!(
        good.validate_anchor(COMMIT, &changed),
        Err(ProjectIdentityError::AnchorSnapshotMismatch {
            expected: source.id().to_string(),
            actual: changed.id().to_string()
        })
    );
    assert_eq!(
        validate_commit("HEAD"),
        Err(ProjectIdentityError::InvalidCommit("HEAD".into()))
    );
    assert_eq!(
        validate_proposal_id("a b"),
        Err(ProjectIdentityError::InvalidProposalId)
    );
}

fn advance(
    base: &[(&str, &str)],
    result: &[(&str, &str)],
    proposal: &str,
    operations: &[FileOperation],
) -> Result<FileIdentityTransition, ProjectIdentityError> {
    let state = descriptor(base).initial_file_identity_state()?;
    advance_file_identities(
        &project(),
        &state,
        proposal,
        &snapshot(base),
        &snapshot(result),
        operations,
    )
}

#[test]
fn a_transition_names_its_project() {
    let transition = advance(&[("a", "1")], &[("a", "2")], "p1", &[]).unwrap();
    assert_eq!(transition.project_id(), &project());
    assert_eq!(transition.proposal_id(), "p1");
}

#[test]
fn a_state_that_does_not_describe_the_base_is_refused() {
    let base = snapshot(&[("a", "1"), ("b", "2")]);
    let mut state = descriptor(&[("a", "1"), ("b", "2")])
        .initial_file_identity_state()
        .unwrap();
    let id = state.files[b"a".as_slice()].file_id.clone();

    let mut duplicated = state.clone();
    duplicated.files.get_mut(b"b".as_slice()).unwrap().file_id = id;
    assert_eq!(
        advance_file_identities(&project(), &duplicated, "p", &base, &base, &[]),
        Err(ProjectIdentityError::DuplicateBaseFileId)
    );

    state.files.get_mut(b"a".as_slice()).unwrap().content_sha256 = [0; 32];
    assert_eq!(
        advance_file_identities(&project(), &state, "p", &base, &base, &[]),
        Err(ProjectIdentityError::BaseIdentitySnapshotMismatch)
    );
}

#[test]
fn operations_that_do_not_match_the_snapshots_are_refused() {
    let rename = |from: &str, to: &str| FileOperation::Rename {
        from: from.into(),
        to: to.into(),
    };
    let copy = |from: &str, to: &str| FileOperation::Copy {
        from: from.into(),
        to: to.into(),
    };
    let split = |from: &str, to: &[&str]| FileOperation::Split {
        from: from.into(),
        to: to.iter().map(|path| path.as_bytes().to_vec()).collect(),
    };
    let base: &[(&str, &str)] = &[("a", "1"), ("k", "9")];
    type Case<'a> = (&'a [(&'a str, &'a str)], FileOperation, &'a str);
    let cases: &[Case<'_>] = &[
        (&[("b", "1")], rename("x", "b"), "rename source is absent"),
        (
            &[("b", "1")],
            rename("a", "x"),
            "rename destination is absent",
        ),
        (
            &[("b", "2")],
            rename("a", "b"),
            "rename needs one removed source",
        ),
        (
            &[("b", "1")],
            copy("x", "b"),
            "copy source is absent from the exact base",
        ),
        (
            &[("b", "1")],
            copy("a", "b"),
            "copy source is absent from the result",
        ),
        (&[("a", "1")], copy("a", "x"), "copy destination is absent"),
        (
            &[("a", "2"), ("b", "1")],
            copy("a", "b"),
            "copy needs an unchanged source",
        ),
        (
            &[("b", "1")],
            split("x", &["b", "c"]),
            "split source is absent",
        ),
        (
            &[("b", "1")],
            split("a", &["b"]),
            "split needs a removed source",
        ),
        (
            &[("b", "1")],
            split("a", &["b", "b"]),
            "split destinations repeat",
        ),
        (
            &[("b", "1")],
            split("a", &["b", "c"]),
            "split destinations must be new",
        ),
    ];
    for (result, operation, expected) in cases {
        let error = advance(base, result, "p", std::slice::from_ref(operation)).unwrap_err();
        let ProjectIdentityError::InvalidOperation(message) = &error else {
            panic!("{operation:?}: {error}");
        };
        assert!(message.starts_with(expected), "{operation:?}: {message}");
    }
}

#[test]
fn proposals_conflict_only_on_new_paths_in_one_namespace() {
    assert_eq!(validate_file_proposals(&[]), Ok(()));
    // Both change an existing path: the composer's business, not a namespace conflict.
    let first = advance(&[("a", "1")], &[("a", "2")], "p1", &[]).unwrap();
    let second = advance(&[("a", "1")], &[("a", "3")], "p2", &[]).unwrap();
    assert_eq!(validate_file_proposals(&[first.clone(), second]), Ok(()));

    let repeated = validate_file_proposals(&[first.clone(), first.clone()]).unwrap_err();
    assert_eq!(repeated.kind, FileNamespaceConflictKind::DuplicateProposal);
    assert_eq!(repeated.proposal_ids, ["p1"]);

    let foreign_base = advance(&[("z", "1")], &[("z", "2")], "p3", &[]).unwrap();
    let foreign = validate_file_proposals(&[first, foreign_base]).unwrap_err();
    assert_eq!(
        foreign.kind,
        FileNamespaceConflictKind::IncompatibleNamespace
    );
    assert_eq!(foreign.proposal_ids, ["p1", "p3"]);
}

#[test]
fn a_descriptor_and_its_identity_state_name_the_enrollment() {
    let good = descriptor(&[("a", "1"), ("b", "2")]);
    let source = snapshot(&[("a", "1"), ("b", "2")]);
    assert_eq!(good.project_id().to_string(), project().as_str());
    assert_eq!(good.anchor_commit(), COMMIT);
    assert_eq!(good.anchor_snapshot(), &source.id());
    let state = good.initial_file_identity_state().unwrap();
    assert_eq!(state.project_id(), &project());
    assert_eq!(state.snapshot(), &source.id());
    let paths: Vec<&[u8]> = state.files().map(|file| file.path.as_slice()).collect();
    assert_eq!(paths, [b"a", b"b"]);
    assert_eq!(state.file_id(b"a"), Some(&good.files()[0].file_id));
    assert_eq!(state.file_id(b"z"), None);
    assert_eq!(base32_value(b'7'), Some(31));
}

#[test]
fn a_transition_carries_its_snapshots_and_the_next_identity_state() {
    let transition = advance(&[("a", "1")], &[("a", "2")], "p1", &[]).unwrap();
    assert_eq!(transition.base(), &snapshot(&[("a", "1")]).id());
    assert_eq!(transition.result(), &snapshot(&[("a", "2")]).id());
    let next = transition.result_identity_state();
    assert_eq!(next.snapshot(), transition.result());
    assert_eq!(
        next.file_id(b"a"),
        Some(&transition.result_files()[0].file_id)
    );
    let Value::Object(change) = transition.changes()[0].to_value() else {
        panic!("a change is an object");
    };
    assert_eq!(change.get("relation"), Some(&text("same_path")));
    assert!(change.get("before").is_some() && change.get("after").is_some());
}

#[test]
fn relations_have_stable_names_and_a_missing_field_is_typed() {
    for (relation, name) in [
        (IdentityRelation::SamePath, "same_path"),
        (IdentityRelation::ExplicitRename, "explicit_rename"),
        (IdentityRelation::New, "new"),
        (IdentityRelation::Removed, "removed"),
        (IdentityRelation::UncertainRename, "uncertain_rename"),
    ] {
        assert_eq!(relation.as_str(), name);
    }
    let (bytes, _) = descriptor(&[]).to_record();
    let record = Record::decode(&bytes, &[&PROJECT_DESCRIPTOR_SCHEMA]).unwrap();
    assert_eq!(
        required_string(&record, "files"),
        Err(ProjectIdentityError::WrongFieldType("files"))
    );
}
