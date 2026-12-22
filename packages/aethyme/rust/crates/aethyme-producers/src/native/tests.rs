use super::*;
#[test]
fn metadata_free_inventory() {
    let doc = discover(
        "inventory/api.md",
        r#"# Usage
Owner: Core
| ID | Feature | Swift source | Tests | Rust | Status | macOS API |
|---|---|---|---|---|---|---|
| API-007 | Read \| write | Old/View.swift | ViewTests | view.rs | done | |
# Usage
[old](#usage) see docs/spec.md#join"#,
    );
    let row = doc.iter().find(|r| r.kind == "inventory").unwrap();
    assert_eq!(row.title, "Read | write");
    assert_eq!(row.owner.as_deref(), Some("Core"));
    assert_eq!(row.id, "API-007");
    assert!(row.references.contains("Old/View.swift"));
    let last = doc.last().unwrap();
    assert_eq!(
        (last.start, last.end, last.anchor.as_str()),
        (6, 7, "usage-1")
    );
    assert!(last.section("playground").is_some());
    assert!(last.references.contains("#usage"));
}
#[test]
fn embedded_help_and_scope() {
    let doc = discover("tool.rs", r#"let guide=include_str!("docs/help.md");"#);
    assert!(doc[0].references.contains("docs/help.md"));
    assert!(discover("archive/guide.md", "# Current")[0].historical);
}
