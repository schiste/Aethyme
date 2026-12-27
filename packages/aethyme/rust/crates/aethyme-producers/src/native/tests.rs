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
#[test]
fn fences_ids_tables_and_configuration_paths() {
    let doc = discover(
        "conf/app.toml",
        "\n# Keys\nID: APP-1\n~~~\n# not a heading\nID: ignored\n~~~\n\
         | ID | Owner |\n| APP-2 | a\\b \\| c |\n|---|\n| | x |\n",
    );
    let section = doc.iter().find(|r| r.anchor == "keys").unwrap();
    assert_eq!(
        (section.kind, section.id.as_str()),
        ("configuration", "APP-1")
    );
    assert_eq!(section.start, 2);
    let rows: Vec<_> = doc.iter().filter(|r| r.kind == "inventory").collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].fields["owner"], "a\\b | c");
    assert_eq!(rows[0].owner.as_deref(), Some("a\\b | c"));
    // Indexing skips the rows and links the posting writer never stores.
    let indexed = index_sections("conf/app.toml", "# Keys\n| ID |\n| APP-3 |\nsee a/b.md");
    assert_eq!(indexed.len(), 1);
    assert!(indexed[0].references.is_empty());
    // A source file contributes only comments and help text.
    let code = discover("src/a.rs", "fn main() {}\n// see docs/a.md\n");
    assert_eq!(code.len(), 1);
    assert_eq!((code[0].kind, code[0].start), ("comment", 2));
    assert!(code[0].section("repo").is_some());
    assert!(code[0].section("").is_none());
}
#[test]
fn a_documents_path_names_its_kind_and_a_row_needs_no_closing_pipe() {
    let doc = discover("docs/adr/0001.md", "# Choice\n");
    assert_eq!(doc[0].kind, "decision");
    let rows = discover("docs/list.md", "| ID | Feature\n| F-1 | Export\n");
    let row = rows.iter().find(|r| r.kind == "inventory").unwrap();
    assert_eq!((row.id.as_str(), row.title.as_str()), ("F-1", "Export"));
    let history = history::extract("abc", "subject line\nProblem\nwhy\n");
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].kind, history[0].start), ("problem", 2));
}
