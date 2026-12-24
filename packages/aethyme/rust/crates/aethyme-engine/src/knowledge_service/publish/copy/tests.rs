use super::*;

#[test]
fn a_shard_that_does_not_match_its_name_is_refused_before_any_write() {
    let dir = tempfile::tempdir().unwrap();
    let (clone, root) = (dir.path().join("clone"), dir.path().join("root"));
    let from = clone.join(".aethyme/knowledge");
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let name = store::digest(b"the previewed records\n");
    let manifest = json!({"schema_version":2,"shards":{"domain":name},"requests":{}}).to_string();
    std::fs::write(from.join("manifest.json"), &manifest).unwrap();
    std::fs::write(from.join(format!("{name}.jsonl")), "other records\n").unwrap();
    let candidate = store::digest(manifest.as_bytes());

    let refused = back(&clone, &root, "initial", &candidate, &json!({}));
    assert_eq!(refused, Err(ALTERED));
    // A manifest that is not the confirmed candidate is refused the same way.
    let refused = back(&clone, &root, "initial", "another", &json!({}));
    assert_eq!(refused, Err(ALTERED));
    assert!(!root.join(".aethyme").exists());
}
