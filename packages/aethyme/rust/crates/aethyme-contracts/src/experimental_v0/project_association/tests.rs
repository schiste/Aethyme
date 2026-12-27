//! Unit tests for the refusals and codes the golden vectors do not carry.

use super::*;

const NONCE: &str = "sha256:5555555555555555555555555555555555555555555555555555555555555555";

fn digest(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

fn association(
    local_key: &str,
    peer_key: &str,
    peer_record: char,
) -> Result<ProjectAssociationDescriptor, ProjectAssociationError> {
    ProjectAssociationDescriptor::new(
        local_key,
        peer_key,
        ProjectId::parse("proj:aaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        ProjectId::parse("proj:bbbbbbbbbbbbbbbbbbbbbbbbba").unwrap(),
        RecordId::parse(&digest('1')).unwrap(),
        RecordId::parse(&digest(peer_record)).unwrap(),
        SourceSnapshotId::parse(&digest('3')).unwrap(),
        SourceSnapshotId::parse(&digest('4')).unwrap(),
        ProjectAssociationNonce::parse(NONCE).unwrap(),
    )
}

#[test]
fn field_specs_gate_only_the_proposal_nonce() {
    let plain = field("local_project_key");
    assert_eq!(plain.name, "local_project_key");
    assert!(plain.required);
    assert_eq!(plain.capability, None);
    let nonce = proposal_nonce_field();
    assert_eq!(nonce.name, "proposal_nonce");
    assert_eq!(
        nonce.capability,
        Some(PROJECT_ASSOCIATION_PROPOSAL_NONCE_CAPABILITY)
    );
}

#[test]
fn a_nonce_needs_its_algorithm_prefix_and_lowercase_hex() {
    for bad in [
        "5".repeat(64),
        format!("sha256:{}", "5".repeat(63)),
        format!("sha256:{}", "A".repeat(64)),
    ] {
        assert_eq!(
            ProjectAssociationNonce::parse(bad),
            Err(ProjectAssociationError::InvalidProposalNonce)
        );
    }
    assert_eq!(
        association("local-one", "peer-two", '2')
            .unwrap()
            .proposal_nonce()
            .as_str(),
        NONCE
    );
}

#[test]
fn both_sides_must_differ_and_use_valid_keys() {
    assert_eq!(
        association("same", "same", '2'),
        Err(ProjectAssociationError::SameStore)
    );
    assert_eq!(
        association("local-one", "peer-two", '1'),
        Err(ProjectAssociationError::SameDescriptor)
    );
    assert_eq!(
        association("-local", "peer-two", '2'),
        Err(ProjectAssociationError::InvalidField("local_project_key"))
    );
}

#[test]
fn a_record_must_be_an_object_with_only_known_members() {
    assert_eq!(
        ProjectAssociationDescriptor::from_record(b"[]"),
        Err(ProjectAssociationError::NotAnObject)
    );
    assert_eq!(
        ProjectAssociationDescriptor::from_record(b"{\"surprise\":1}"),
        Err(ProjectAssociationError::UnknownField)
    );
    let (bytes, _) = association("local-one", "peer-two", '2')
        .unwrap()
        .to_record();
    let same_store = String::from_utf8(bytes)
        .unwrap()
        .replace("peer-two", "local-one");
    assert_eq!(
        ProjectAssociationDescriptor::from_record(same_store.as_bytes()),
        Err(ProjectAssociationError::SameStore)
    );
}

#[test]
fn every_error_has_its_stable_code() {
    use ProjectAssociationError as E;
    let cases = [
        (E::TooLarge, "too_large"),
        (E::NonCanonical, "non_canonical"),
        (E::NotAnObject, "not_an_object"),
        (E::UnknownField, "unknown_field"),
        (E::InvalidField("f"), "invalid_field"),
        (E::SameStore, "same_store"),
        (E::SameProjectId, "same_project_id"),
        (E::SameDescriptor, "same_descriptor"),
        (E::InvalidProposalNonce, "invalid_proposal_nonce"),
        (
            E::Project(ProjectIdentityError::InvalidProjectId("x".into())),
            "invalid_project_id",
        ),
        (E::Record(RecordError::NotAnObject), "not_an_object"),
        (
            E::CanonicalJson(canonical_json::CanonicalJsonError::TooLarge),
            "too_large",
        ),
    ];
    for (error, code) in cases {
        assert_eq!(error.code(), code, "{error}");
    }
}
