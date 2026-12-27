//! Unit tests for what the golden vectors cannot reach: the allocation-free
//! size measurement and the parser's refusal paths.

use super::*;

fn string(text: &str) -> Value {
    Value::String(text.to_string())
}

fn object_of(members: Vec<(&str, Value)>) -> Value {
    Value::Object(
        Object::new(
            members
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
        )
        .unwrap(),
    )
}

/// The measured size is the encoded length, and one byte less than that
/// length is refused.
fn assert_measures_exactly(value: &Value) {
    let length = value.to_canonical_bytes().len();
    assert_eq!(
        bounded_canonical_size(value, length),
        Some(length),
        "{value:?}"
    );
    assert_eq!(bounded_canonical_size(value, length - 1), None, "{value:?}");
}

#[test]
fn an_empty_object_reports_itself_empty() {
    assert!(Object::default().is_empty());
    assert_eq!(Object::default().len(), 0);
    let one = Object::new(vec![("a".into(), Value::Bool(true))]).unwrap();
    assert!(!one.is_empty());
}

#[test]
fn measured_size_is_the_encoded_length_for_every_value_kind() {
    for value in [
        Value::Bool(true),
        Value::Bool(false),
        Value::Integer(0),
        Value::Integer(-MAX_SAFE_INTEGER),
        string(""),
        string("plain é \u{1F600}"),
        string("\"\\\u{8}\u{c}\n\r\t\u{1}"),
        Value::Array(Vec::new()),
        Value::Array(vec![Value::Integer(1), string("b"), Value::Bool(false)]),
        object_of(Vec::new()),
        object_of(vec![("a", Value::Integer(1)), ("b", string("c"))]),
        object_of(vec![("a", Value::Array(vec![object_of(Vec::new())]))]),
    ] {
        assert_measures_exactly(&value);
    }
}

#[test]
fn measurement_refuses_what_the_profile_refuses() {
    let limit = MAX_DOCUMENT_BYTES;
    let too_long = "a".repeat(MAX_STRING_BYTES + 1);
    let mut deep = Value::Array(Vec::new());
    let mut deep_object = object_of(Vec::new());
    for _ in 0..MAX_DEPTH {
        deep = Value::Array(vec![deep]);
        deep_object = object_of(vec![("a", deep_object)]);
    }
    let wide_object = Value::Object(
        Object::new(
            (0..=MAX_CONTAINER_ENTRIES)
                .map(|index| (index.to_string(), Value::Bool(true)))
                .collect(),
        )
        .unwrap(),
    );
    for value in [
        Value::Integer(MAX_SAFE_INTEGER + 1),
        string(&too_long),
        string("\u{FDD0}"),
        string("\u{FFFF}"),
        Value::Array(vec![Value::Bool(true); MAX_CONTAINER_ENTRIES + 1]),
        wide_object,
        deep,
        deep_object,
    ] {
        assert_eq!(bounded_canonical_size(&value, limit), None);
    }
    // Not even the two brackets fit.
    assert_eq!(bounded_canonical_size(&Value::Array(Vec::new()), 1), None);
    assert_eq!(bounded_canonical_size(&object_of(Vec::new()), 1), None);
}

#[test]
fn array_measurement_matches_the_encoding_and_honours_every_bound() {
    let items = vec![Value::Integer(10), string("x")];
    let length = Value::Array(items.clone()).to_canonical_bytes().len();
    assert_eq!(bounded_canonical_array_size(&items, length), Some(length));
    for limit in 0..length {
        assert_eq!(bounded_canonical_array_size(&items, limit), None, "{limit}");
    }
    let many = vec![Value::Bool(true); MAX_CONTAINER_ENTRIES + 1];
    assert_eq!(
        bounded_canonical_array_size(&many, MAX_DOCUMENT_BYTES),
        None
    );
}

#[test]
fn every_refusal_path_of_the_parser_reports_its_code_and_offset() {
    let syntax = |input: &str, offset, expected| {
        assert_eq!(
            parse(input.as_bytes()),
            Err(CanonicalJsonError::Syntax { offset, expected }),
            "{input:?}"
        );
    };
    syntax("{\"a\" 1}", 5, "':'");
    syntax("{\"a\":1 2}", 7, "',' or '}'");
    syntax("[1 2]", 3, "',' or ']'");
    syntax("-x", 1, "a digit");
    syntax("\"abc", 4, "'\"'");
    syntax("tru", 0, "a value");
    syntax("nul", 0, "a value");
}

#[test]
fn an_object_with_too_many_members_is_refused_while_parsing() {
    let members: Vec<String> = (0..=MAX_CONTAINER_ENTRIES)
        .map(|index| format!("\"{index}\":1"))
        .collect();
    let input = format!("{{{}}}", members.join(","));
    assert_eq!(
        parse(input.as_bytes()).map_err(|error| error.code()),
        Err("too_many_entries")
    );
}
