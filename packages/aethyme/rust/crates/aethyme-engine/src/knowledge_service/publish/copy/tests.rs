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

    let refused = back(&clone, &root, "initial", &candidate, &json!({}), b"", || {});
    assert_eq!(refused, Err(ALTERED));
    // A manifest that is not the confirmed candidate is refused the same way.
    let refused = back(&clone, &root, "initial", "another", &json!({}), b"", || {});
    assert_eq!(refused, Err(ALTERED));
    assert!(!root.join(".aethyme").exists());
}

#[test]
fn no_other_writer_gets_in_between_the_check_and_the_rename() {
    let dir = tempfile::tempdir().unwrap();
    let (clone, root) = (dir.path().join("clone"), dir.path().join("root"));
    let (from, to) = (
        clone.join(".aethyme/knowledge"),
        root.join(".aethyme/knowledge"),
    );
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let manifest = "{\"requests\":{},\"schema_version\":2,\"shards\":{}}\n";
    std::fs::write(from.join("manifest.json"), manifest).unwrap();
    std::fs::write(to.join("selection.json"), "as read").unwrap();
    let candidate = store::digest(manifest.as_bytes());
    let publish = |input: &[u8], between: &dyn Fn()| {
        back(
            &clone,
            &root,
            "initial",
            &candidate,
            &json!({}),
            input,
            between,
        )
    };

    // An edit saved since the selection was read.
    assert_eq!(publish(b"older", &|| {}).unwrap_err().0, "stale");
    // A writer that already holds the lock, such as an approval being applied.
    let held = store::writer_lock(&root).unwrap();
    assert_eq!(publish(b"as read", &|| {}), Err(BUSY));
    drop(held);
    assert!(!to.join("manifest.json").exists());

    let locked = std::cell::Cell::new(false);
    publish(b"as read", &|| {
        locked.set(store::writer_lock(&root).is_err());
    })
    .unwrap();
    assert!(locked.get(), "an approval here would have been overwritten");
    assert!(to.join("manifest.json").exists());
}
