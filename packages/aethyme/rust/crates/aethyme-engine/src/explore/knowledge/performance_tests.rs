use super::*;
use std::fs;

#[test]
fn literal_read_respects_ignores_hidden_paths_and_pathspec_characters() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap()
            .success()
    );
    fs::write(root.join(".gitignore"), "ignore.md\n").unwrap();
    for file in ["doc[1].md", "doc1.md", "ignore.md", ".private.md"] {
        fs::write(root.join(file), "# First\nVisible content").unwrap();
    }
    for (q, expected) in [
        ("DOC[1].md#first", 1),
        ("ignore.md", 0),
        (".private.md", 0),
        ("doc*.md", 0),
        ("../other.md", 0),
    ] {
        let mut c = Catalog::default();
        local::collect(
            root,
            &mut c,
            q,
            "read",
            Instant::now() + Duration::from_secs(3),
        );
        let r = rank::search(&c, q, "read", 5);
        assert_eq!(r["citations"].as_array().unwrap().len(), expected, "{q}");
        if expected > 0 {
            assert!(c.scan.exact_path);
            assert_eq!(c.scan.eligible, 1);
        }
    }
}

#[test]
fn bounded_selection_prefers_evidence_and_respects_both_limits() {
    let mut w = window::Window::default();
    for i in 0..50 {
        w.offer(
            i,
            "noise.md",
            "topic".repeat(48000),
            "topic evidence",
            &["topic", "evidence"],
        );
    }
    assert!(!w.focused(50));
    w.offer(
        50,
        "archive/topic.md",
        "# Topic evidence".into(),
        "topic evidence",
        &["topic", "evidence"],
    );
    assert!(!w.focused(51));
    w.offer(
        51,
        "current.md",
        "# Topic evidence".into(),
        "topic evidence",
        &["topic", "evidence"],
    );
    assert!(w.focused(52));
    let selected: Vec<_> = w.finish().collect();
    assert!(selected.iter().any(|(i, _)| *i == 51));
    assert!(selected.len() <= window::WINDOW);
    assert!(selected.iter().map(|(_, s)| s.len()).sum::<usize>() <= 768 * 1024);
}

#[test]
fn diverse_sections_and_non_matches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (file, body) in [
        ("a.md", "# Delivery rate\n## Delivery rate\n"),
        ("b.md", "# Rate controls\nTune delivery."),
        ("c.md", "# What can we do with the old schedule?"),
    ] {
        fs::write(root.join(file), body).unwrap();
    }
    let mut c = Catalog::default();
    let q = "What can we do with the delivery rate?";
    local::collect(
        root,
        &mut c,
        q,
        "search",
        Instant::now() + Duration::from_secs(5),
    );
    let r = rank::search(&c, q, "search", 2);
    assert_eq!(r["citations"][0]["path"], "a.md");
    assert_eq!(r["citations"][1]["path"], "b.md");
    assert_eq!(c.scan.unparsed, 1);
    assert!(c.incomplete);
    assert!(
        rank::search(&c, "What can we do with the xylophone?", "search", 3)["citations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn one_term_and_unicode_remain_searchable() {
    let words = lexical::terms("système");
    let mut w = window::Window::default();
    let body = format!("{}SYSTÈME", "ü".repeat(255));
    w.offer(0, "guide.md", body, "système", &words);
    assert!(!w.focused(50));
    assert_eq!(w.finish().count(), 1);
    assert_eq!(lexical::terms("go"), vec!["go"]);
}
