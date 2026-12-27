use super::*;
#[cfg(unix)]
mod open;

#[cfg(unix)]
#[test]
fn shared_postings_respect_checkout_edits_deletes_and_exclusions() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let paths = vec!["one.md".to_string(), "two.md".into()];
    for dir in [&a, &b] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join(&paths[0]), "# Replacing filters\nclean water").unwrap();
        std::fs::write(dir.join(&paths[1]), "# Thermostat\nremove battery").unwrap();
    }
    let mut db = Connection::open_in_memory().unwrap();
    schema::init(&db).unwrap();
    let mut probe = |root: &Path, visible: &[String], q: &str| {
        let mut stats = Stats::default();
        let live = refresh::sync(
            &mut db,
            root,
            visible,
            Instant::now() + Duration::from_secs(2),
            &mut stats,
        )
        .unwrap();
        let hits = select::best(&db, &live, q).unwrap();
        (
            stats,
            hits.into_iter()
                .map(|h| h.path.to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(probe(&a, &paths, "water").0.built, 2);
    assert_eq!(probe(&a, &paths, "water").0.reused, 2);
    assert_eq!(probe(&b, &paths, "water").0.shared, 2);
    let next = b.join("updated");
    std::fs::write(&next, "# Replacing filters\nclean steam").unwrap();
    std::fs::rename(next, b.join(&paths[0])).unwrap();
    let (stats, hits) = probe(&b, &paths, "water");
    assert_eq!((stats.reused, stats.built, hits.len()), (1, 1, 0));
    assert_eq!(probe(&a, &paths, "water").1, paths[0..1]);
    assert!(probe(&b, &paths[1..], "steam").1.is_empty());
    assert_eq!(probe(&b, &paths, "steam").1, paths[..1]);
    std::fs::remove_file(b.join(&paths[0])).unwrap();
    assert!(probe(&b, &paths, "steam").1.is_empty());
    assert_eq!(probe(&a, &paths, "battery").1, paths[1..]);
}

#[cfg(unix)]
#[test]
fn linked_files_and_generated_files_have_no_postings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::write(root.join("generated.md"), "DO NOT EDIT\nsecret").unwrap();
    std::os::unix::fs::symlink("generated.md", root.join("link.md")).unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    schema::init(&db).unwrap();
    let paths = vec!["generated.md".into(), "link.md".into()];
    let s = &mut Stats::default();
    let map = refresh::sync(
        &mut db,
        root,
        &paths,
        Instant::now() + Duration::from_secs(2),
        s,
    )
    .unwrap();
    assert!(map.is_empty());
    assert_eq!(s.built, 0);
}

#[test]
fn keep_handwritten_guides_about_generators() {
    let excluded = BTreeSet::new();
    assert!(native_scan::eligible(
        "guides/generated-icons.md",
        &excluded
    ));
    for p in [
        "generated/icons.md",
        "docs/generated.md",
        "docs/example.generated.md",
        "src/generated.rs",
    ] {
        assert!(!native_scan::eligible(p, &excluded));
    }
}
