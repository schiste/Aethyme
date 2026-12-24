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

/// A clone holding one valid empty-catalogue candidate with `shards` named.
fn staged(
    manifest: &str,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let (clone, root) = (dir.path().join("clone"), dir.path().join("root"));
    std::fs::create_dir_all(clone.join(".aethyme/knowledge")).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(clone.join(".aethyme/knowledge/manifest.json"), manifest).unwrap();
    let candidate = store::digest(manifest.as_bytes());
    (dir, clone, root, candidate)
}

const EMPTY: &str = "{\"requests\":{},\"schema_version\":2,\"shards\":{}}\n";

#[test]
fn a_candidate_that_cannot_be_checked_is_never_copied() {
    let absent = "0".repeat(64);
    for manifest in [
        "not json".to_owned(),
        "{\"shards\":[]}".to_owned(),
        "{\"shards\":{\"d\":\"../selection\"}}".to_owned(),
        "{\"shards\":{\"d\":7}}".to_owned(),
        format!("{{\"shards\":{{\"d\":\"{absent}\"}}}}"),
        // Every byte matches, but the catalogue does not load.
        "{\"shards\":{}}".to_owned(),
    ] {
        let (_dir, clone, root, candidate) = staged(&manifest);
        let refused = back(&clone, &root, "initial", &candidate, &json!({}), b"", || {});
        assert_eq!(refused, Err(ALTERED), "{manifest}");
        assert!(!root.join(".aethyme").exists());
    }
    let (_dir, clone, root, _) = staged(EMPTY);
    std::fs::remove_file(clone.join(".aethyme/knowledge/manifest.json")).unwrap();
    let refused = back(&clone, &root, "initial", "any", &json!({}), b"", || {});
    assert_eq!(refused, Err(ALTERED));
}

#[test]
fn a_linked_or_moved_on_checkout_is_left_alone() {
    let (dir, clone, root, candidate) = staged(EMPTY);
    let publish = |base: &str, between: &dyn Fn()| {
        back(
            &clone,
            &root,
            base,
            &candidate,
            &json!({"a":1}),
            b"as read",
            between,
        )
    };
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join(".aethyme")).unwrap();
        let refused = publish("initial", &|| {}).unwrap_err();
        assert_eq!(refused.0, "denied");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        std::fs::remove_file(root.join(".aethyme")).unwrap();
    }
    std::fs::create_dir_all(root.join(".aethyme")).unwrap();
    std::fs::write(root.join(".aethyme/knowledge"), "").unwrap();
    assert_eq!(publish("initial", &|| {}).unwrap_err().0, "denied");
    std::fs::remove_file(root.join(".aethyme/knowledge")).unwrap();

    let to = root.join(".aethyme/knowledge");
    std::fs::create_dir(&to).unwrap();
    std::fs::write(to.join("selection.json"), "as read").unwrap();
    assert_eq!(
        publish("another", &|| {}),
        Err(("stale", "The catalogue changed here while publishing."))
    );
    assert_eq!(
        std::fs::read(to.join("selection.json")).unwrap(),
        b"as read"
    );
    #[cfg(unix)]
    {
        std::fs::remove_file(to.join("selection.json")).unwrap();
        std::fs::write(outside.join("chosen"), "as read").unwrap();
        std::os::unix::fs::symlink(outside.join("chosen"), to.join("selection.json")).unwrap();
        assert_eq!(publish("initial", &|| {}).unwrap_err().0, "stale");
        std::fs::remove_file(to.join("selection.json")).unwrap();
        std::fs::write(to.join("selection.json"), "as read").unwrap();
    }
    assert!(!to.join("manifest.json").exists());

    // A target that cannot be replaced fails without naming a new manifest.
    let blocked = publish("initial", &|| {
        std::fs::create_dir(to.join("manifest.json")).unwrap();
    });
    assert_eq!(blocked, Err(FAILED));
    assert!(to.join("manifest.json").is_dir());
    assert!(std::fs::read_dir(&to).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".publish-")
    }));
}

#[test]
fn shards_left_behind_are_counted_and_kept() {
    let (_dir, clone, root, candidate) = staged(EMPTY);
    let to = root.join(".aethyme/knowledge");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("selection.json"), "as read").unwrap();
    for name in ["older.jsonl", "oldest.jsonl", "delivery.json"] {
        std::fs::write(to.join(name), "kept").unwrap();
    }
    let left = back(
        &clone,
        &root,
        "initial",
        &candidate,
        &json!({"a":1}),
        b"as read",
        || {},
    );
    assert_eq!(left, Ok(2));
    assert_eq!(
        std::fs::read_to_string(to.join("selection.json")).unwrap(),
        "{\n  \"a\": 1\n}\n"
    );
    assert_eq!(
        std::fs::read_to_string(to.join("manifest.json")).unwrap(),
        EMPTY
    );
    assert!(to.join("older.jsonl").exists());
}
