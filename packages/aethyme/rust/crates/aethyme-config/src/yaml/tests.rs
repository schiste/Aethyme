//! Unit tests for the helpers behind the strict YAML subset.

use super::*;

fn context(text: &str) -> Context<'_> {
    Context {
        path: Path::new("gates.yaml"),
        text,
        index: LineIndex::new(text),
        document: noyalib::cst::parse_document(text).unwrap(),
        spans: ConfigSpans::default(),
    }
}

#[test]
fn a_root_value_is_located_whether_it_is_a_token_or_a_node() {
    let location = Some(Location { line: 2, column: 1 });
    assert_eq!(root_value_location(&context("# c\nnull\n")), location);
    assert_eq!(root_value_location(&context("# c\na: 1\n")), location);
    assert_eq!(root_value_location(&context("# c\n")), None);
}

#[test]
fn a_tagged_value_that_reaches_conversion_is_refused() {
    let typed: noyalib::Value = noyalib::from_str("x: !custom 1\n").unwrap();
    let noyalib::Value::Mapping(mapping) = typed else {
        panic!("a mapping");
    };
    let value = mapping.into_iter().next().unwrap().1;
    assert!(matches!(value, noyalib::Value::Tagged(_)));
    let error = convert_value(&mut context("x: 1\n"), value, "x", "x", None).unwrap_err();
    assert_eq!(error.code(), "yaml_tag");
    assert!(error.to_string().contains("!custom"), "{error}");
}

#[test]
fn leading_anchors_are_not_part_of_a_scalar() {
    assert_eq!(strip_node_properties(" &a 12 "), "12");
    assert_eq!(strip_node_properties("&a &b x"), "x");
    assert_eq!(strip_node_properties("&a"), "");
}

#[test]
fn core_integers_cover_signs_radixes_and_the_i64_bounds() {
    assert_eq!(parse_core_integer("-0x10"), CoreInteger::InRange(-16));
    assert_eq!(parse_core_integer("+0o7"), CoreInteger::InRange(7));
    assert_eq!(parse_core_integer(&"9".repeat(40)), CoreInteger::OutOfRange);
    assert_eq!(parse_core_integer("0x"), CoreInteger::NotInteger);
    assert_eq!(parse_core_integer("1_000"), CoreInteger::NotInteger);
}

/// The source spelling decides whether a number the loader widened to a float
/// was an integer; without a source span only its value can.
#[test]
fn a_float_is_judged_by_its_source_text_or_else_by_its_value() {
    let convert = |float: f64, query: &str| {
        let value = noyalib::Value::Number(noyalib::Number::Float(float));
        convert_value(&mut context("x: 7\n"), value, "x", query, None)
    };
    assert_eq!(convert(7.0, "x").unwrap(), toml::Value::Integer(7));
    assert_eq!(convert(1.5, "absent").unwrap(), toml::Value::Float(1.5));
    assert_eq!(
        convert(1.0e30, "absent").unwrap_err().code(),
        "yaml_integer_range"
    );
}
