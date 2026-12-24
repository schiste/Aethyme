use super::*;

#[test]
fn whole_lines_decide_and_the_nearest_copy_wins() {
    let text = "a\nrule\nb\nrule\nc\n";
    assert_eq!(locate(text, "rule", 2), Found::Current);
    assert_eq!(locate(text, "rule\nc", 1), Found::Moved(4, 5, 1));
    assert_eq!(locate(text, "rule", 5), Found::Moved(4, 4, 2));
    assert_eq!(locate("a rule\n", "rule", 1), Found::Changed);
    assert_eq!(locate("", "rule", 1), Found::Changed);
    // A passage that ends in a blank line keeps that line.
    assert_eq!(locate("a\nrule\n\nb\n", "rule\n", 2), Found::Current);
    assert_eq!(locate("a\nrule\n\n", "rule\n", 1), Found::Moved(2, 3, 1));
    assert_eq!(locate("rule\nb\n", "rule\n", 1), Found::Changed);
}

fn snapshot(body: &str) -> Snapshot {
    let entry = json!({"node":{"id":"r","kind":"requirement","layer":"intent","home":"d","partial":false,
            "source":{"path":"docs/rules.md","revision":"one","start_line":1,"end_line":1},"profile":{"id":"r","revision":"one"}},
        "governance":null,"terms":null,"links":[],
        "resource":{"id":"r","revision":"one",
            "lifecycle":{"editorial":"draft","applicability":"current","implementation":"not_applicable","authority":"advisory","visibility":"public"},
            "provenance":{"source":"docs/rules.md","source_revision":"one","actor":"automation","rationale":"Selected public document excerpt"},
            "editions":[{"language":"en","edition":"source","title":"Rule","body":body}]}});
    let mut snapshot = Snapshot::default();
    let entry = serde_json::from_value(entry).unwrap();
    snapshot.entries.insert("r".into(), entry);
    snapshot
}

fn checked(root: &Path, edition: &str) -> Value {
    let row = json!({"id":"r","origin":"declared","edition":edition,"start_line":1,"end_line":1,"summary":"Queue","excerpt":"Queue builds"});
    let mut output = json!({"citations":[row]});
    check(root, &snapshot("Queue builds"), &mut output);
    output["citations"][0].take()
}

#[test]
fn moved_text_is_followed_and_changed_text_is_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("docs/rules.md");
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(&file, "Queue builds\n").unwrap();
    let row = checked(dir.path(), "source");
    assert_eq!(
        (&row["source_check"], &row["start_line"]),
        (&json!("current"), &json!(1))
    );

    std::fs::write(&file, "# Rules\r\n\r\nQueue builds\r\n").unwrap();
    let row = checked(dir.path(), "source");
    assert_eq!(
        (&row["source_check"], &row["end_line"]),
        (&json!("moved"), &json!(3))
    );
    assert_eq!(row["excerpt"], "Queue builds");

    std::fs::write(&file, "Never queue builds\n").unwrap();
    let row = checked(dir.path(), "source");
    assert_eq!(row["source_check"], "changed");
    assert!(row["excerpt"].is_null() && row["summary"].is_null());

    std::fs::remove_file(&file).unwrap();
    assert_eq!(checked(dir.path(), "source")["source_check"], "changed");
    // Authored wording such as a proposal does not quote a file.
    assert!(
        checked(dir.path(), "proposal")
            .get("source_check")
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn a_link_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("rules.md"), "Queue builds\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("docs")).unwrap();
    assert_eq!(checked(dir.path(), "source")["source_check"], "changed");
}
