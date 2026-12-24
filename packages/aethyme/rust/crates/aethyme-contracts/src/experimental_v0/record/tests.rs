//! Unit tests for state readings and the invariants decoding establishes.

use super::*;

static STATE_SCHEMA: RecordSchema = RecordSchema {
    name: "test.state/v0",
    fields: &[FieldSpec {
        name: "capture",
        required: false,
        kind: FieldKind::State(&["complete"]),
        capability: None,
    }],
    capabilities: &[],
};

fn decode(input: &str) -> Result<Record, RecordError> {
    Record::decode(input.as_bytes(), &[&STATE_SCHEMA])
}

#[test]
fn a_reading_matches_only_its_own_known_value() {
    assert!(StateReading::Known("complete").is("complete"));
    assert!(!StateReading::Known("complete").is("partial"));
    assert!(!StateReading::Unrecognized("complete").is("complete"));
    assert!(!StateReading::Unknown.is("unknown"));
}

#[test]
#[should_panic(expected = "is not a state field of test.state/v0")]
fn reading_a_field_that_is_not_a_state_is_a_caller_bug() {
    let record = decode("{\"schema\":\"test.state/v0\"}").unwrap();
    record.state("schema");
}

#[test]
#[should_panic(expected = "decode checked that state fields are strings")]
fn a_non_string_state_that_bypassed_decoding_is_not_read_as_a_value() {
    let object = Object::new(vec![("capture".into(), Value::Integer(1))]).unwrap();
    let record = Record {
        schema: &STATE_SCHEMA,
        object,
    };
    record.state("capture");
}

#[test]
#[should_panic(expected = "checked to be a string")]
fn set_members_are_only_read_as_strings_after_they_were_checked() {
    string_of(&Value::Bool(true));
}

#[test]
fn a_requires_set_with_a_non_string_member_is_refused() {
    assert_eq!(
        decode("{\"requires\":[1],\"schema\":\"test.state/v0\"}").unwrap_err(),
        RecordError::WrongType {
            field: "requires".into()
        }
    );
}

#[test]
fn a_requires_member_that_is_not_an_array_is_refused() {
    assert_eq!(
        decode("{\"requires\":\"x\",\"schema\":\"test.state/v0\"}").unwrap_err(),
        RecordError::WrongType {
            field: "requires".into()
        }
    );
}
