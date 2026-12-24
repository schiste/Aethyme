//! Rewriting the calls of one crate path to another in Rust source.

use aethyme_graph_indexer::replace_rust_calls;

#[test]
fn only_direct_calls_of_the_path_are_rewritten() {
    let source = "fn f() {\n    crate::a::old(1);\n    crate::a::old(crate::a::old(2));\n    \
                  let g = crate::a::old;\n    g(3);\n    x.old();\n    (h)(4);\n    \
                  // crate::a::old()\n    let s = \"crate::a::old()\";\n    m!(crate::a::old());\n}\n";
    let (updated, count) =
        replace_rust_calls(source, "crate::a::old", "crate::b::new_one").unwrap();
    assert_eq!(count, 3);
    assert_eq!(
        updated,
        source
            .replacen("crate::a::old(1)", "crate::b::new_one(1)", 1)
            .replacen(
                "crate::a::old(crate::a::old(2))",
                "crate::b::new_one(crate::b::new_one(2))",
                1
            )
    );
    assert_eq!(
        replace_rust_calls("fn f() {}\n", "crate::a", "crate::b").unwrap(),
        ("fn f() {}\n".to_owned(), 0)
    );
}

#[test]
fn paths_outside_the_crate_and_broken_source_are_refused() {
    for (from, to) in [
        ("crate::a", "crate::a"),
        ("a::b", "crate::a"),
        ("crate::a", "other::a"),
        ("crate::", "crate::a"),
        ("crate::a", "crate::1b"),
        ("crate::a", "crate::b-c"),
    ] {
        let error = replace_rust_calls("fn f() {}", from, to).unwrap_err();
        assert!(
            error.contains("distinct crate-qualified paths"),
            "{from} {to}"
        );
    }
    let error = replace_rust_calls("fn f( {", "crate::a", "crate::b").unwrap_err();
    assert!(error.contains("parseable source"), "{error}");
    let error = replace_rust_calls("fn f() { crate::a(); }", "crate::a", "crate::fn").unwrap_err();
    assert!(error.contains("invalid Rust syntax"), "{error}");
}
