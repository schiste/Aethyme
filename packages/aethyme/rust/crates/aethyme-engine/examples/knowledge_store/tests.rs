use super::*;

#[test]
fn same_results_survive_replacement_compaction_and_reopen() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("rows");
    std::fs::write(
        &fixture,
        concat!(
            r#"{"id":"a","path":"one","symbol":"X","text":"shared A","depends_on":["b"]}"#,
            "\n",
            r#"{"id":"b","path":"two","symbol":"X","text":"shared B","depends_on":[]}"#,
            "\n"
        ),
    )
    .unwrap();
    let (rows, _) = data::load(&fixture).unwrap();
    assert_eq!(rows.len(), 8);
    for backend in ["sqlite", "redb", "snapshot"] {
        let dir = tempfile::tempdir().unwrap();
        let data = trial::run(backend, &rows, dir.path(), 2).unwrap();
        assert_eq!(data["verified_postings"], 8);
        assert_eq!(data["mutation"]["samples"], 2);
        assert!(data["mutation"]["p99_ns"].is_null());
    }
}

#[test]
fn dangling_dependencies_and_duplicate_ids_reject_the_fixture() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("rows");
    let row = r#"{"id":"a","path":"one","symbol":"X","text":"shared A","depends_on":["b"]}"#;
    std::fs::write(&fixture, row).unwrap();
    assert!(data::load(&fixture).is_err());
    std::fs::write(&fixture, format!("{row}\n{row}")).unwrap();
    assert!(data::load(&fixture).is_err());
}
