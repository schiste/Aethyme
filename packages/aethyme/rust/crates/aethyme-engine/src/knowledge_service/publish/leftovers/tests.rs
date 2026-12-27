use super::*;
use std::fs::File;

#[test]
fn only_old_entries_with_publish_names_go_and_links_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let (scratch, root) = (dir.path().join("scratch"), dir.path().join("root"));
    let catalogue = root.join(".aethyme/knowledge");
    let outside = dir.path().join("outside");
    for made in [&scratch, &catalogue, &outside] {
        std::fs::create_dir_all(made).unwrap();
    }
    let past = SystemTime::now() - KEPT - Duration::from_secs(60);
    let age = |path: &Path| File::open(path).unwrap().set_modified(past).unwrap();
    let clones = ["knowledge-publish-abc123", "knowledge-publish-notes"];
    for name in clones {
        std::fs::create_dir(scratch.join(name)).unwrap();
        age(&scratch.join(name));
    }
    std::fs::create_dir(scratch.join("knowledge-publish-new456")).unwrap();
    for name in [".publish-abc123", ".publish-manifest", "kept.jsonl"] {
        std::fs::write(catalogue.join(name), "x").unwrap();
        age(&catalogue.join(name));
    }
    std::fs::write(outside.join("file"), "x").unwrap();
    age(&outside.join("file"));
    std::os::unix::fs::symlink(&outside, scratch.join("knowledge-publish-link00")).unwrap();

    sweep(&scratch, &root);
    assert!(!scratch.join(clones[0]).exists());
    assert!(scratch.join(clones[1]).exists(), "not a publish name");
    assert!(scratch.join("knowledge-publish-new456").exists());
    assert!(!catalogue.join(".publish-abc123").exists());
    assert!(catalogue.join(".publish-manifest").exists());
    assert!(catalogue.join("kept.jsonl").exists());
    assert!(outside.join("file").exists());
}
