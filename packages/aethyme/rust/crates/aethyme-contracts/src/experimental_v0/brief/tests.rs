//! Unit tests for brief record shapes the golden vectors do not carry.

use super::*;

#[test]
fn a_non_string_token_profile_is_refused_by_the_record_rules() {
    let input =
        format!("{{\"intent\":\"x\",\"schema\":\"{BRIEF_SCHEMA_NAME}\",\"token_profile\":1}}");
    let errors = Brief::from_record(input.as_bytes()).unwrap_err();
    assert_eq!(errors.0.len(), 1);
    assert_eq!(errors.0[0].code(), "wrong_type");
}

#[test]
fn problems_are_listed_with_their_path_or_as_the_whole_brief() {
    let errors = BriefErrors(vec![
        BriefError::at("", BriefErrorKind::NotAnObject),
        BriefError::at("intent", BriefErrorKind::MissingField),
    ]);
    assert_eq!(
        errors.to_string(),
        "the decision brief has 2 problem(s):\n- brief: a brief must be a JSON object\n- intent: missing\n"
    );
}
