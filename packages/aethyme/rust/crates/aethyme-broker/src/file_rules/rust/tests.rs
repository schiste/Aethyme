use super::super::*;
use super::{measure, supported};

#[test]
fn rust_shape_ratchet_applies_after_a_rename_and_preserves_existing_debt() {
    let policy = FileRulesPolicy::default();
    let five = b"fn a(){} fn b(){} fn c(){} fn d(){} fn e(){}";
    let mut sample = FileSample {
        path: "src/lib.rs".into(),
        old_path: None,
        base: None,
        head: measure(five),
    };
    let findings = evaluate(&policy, std::slice::from_ref(&sample));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, FileRuleLevel::Error);
    sample.old_path = Some("src/old.rs".into());
    sample.base = Some(measure(five));
    assert!(evaluate(&policy, &[sample]).is_empty());
}

#[test]
fn rust_shape_exclusions_and_size_warning_are_distinct() {
    assert!(supported("src/lib.rs"));
    assert!(!supported("src/tests.rs"));
    assert!(!supported("target/debug/build/gen.rs"));
    assert!(default_excluded("tests/foo.rs"));
    assert!(measure(&[255]).partial);
    let sample = FileSample {
        path: "src/lib.rs".into(),
        old_path: None,
        base: None,
        head: measure("const A:u8=1;\n".repeat(401).as_bytes()),
    };
    let findings = evaluate(&FileRulesPolicy::default(), &[sample]);
    assert_eq!(findings[0].rule, FileRule::Lines);
    assert_eq!(findings[0].severity, FileRuleLevel::Warning);
}
