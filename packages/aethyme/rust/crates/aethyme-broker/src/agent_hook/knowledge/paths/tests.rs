use super::*;

#[test]
fn a_scope_governs_its_file_its_directory_and_its_gate_only() {
    let index = json!({"governs":{
        "file":{"paths":["src/a.rs"],"gates":[]},
        "tree":{"paths":["docs/"],"gates":["unit"]}}});
    let ask = |path: &str, gate: &str| governing(&index, &[path.into()], &[gate.into()]);
    assert_eq!(ask("src/a.rs", ""), ["file"]);
    assert_eq!(ask("docs/deep/b.md", ""), ["tree"]);
    assert_eq!(ask("other", "unit"), ["tree"]);
    // A directory claim touches the governed file inside it.
    assert_eq!(ask("src/", ""), ["file"]);
    for path in ["src/a.rs.bak", "docs.md", "src/b.rs"] {
        assert!(ask(path, "lint").is_empty(), "{path}");
    }
    assert!(governing(&json!({}), &["src/a.rs".into()], &[]).is_empty());
}

#[test]
fn state_is_kept_per_agent_and_forgotten_for_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    assert!(!on(dir.path()));
    for session in [1, 2] {
        let mut shown = shown::open(dir.path(), session).unwrap();
        // A second call waits for no one: it skips.
        assert!(shown::open(dir.path(), session).is_none());
        for agent in ["parent", "child"] {
            shown.put(agent, json!({"status":"missing","held":{"a":"mark"}}));
        }
        shown.save();
    }
    assert!(on(dir.path()));
    shown::forget(dir.path(), "parent");
    for session in [1, 2] {
        let shown = shown::open(dir.path(), session).unwrap();
        assert!(shown.value["agents"]["parent"].is_null());
        assert_eq!(shown.value["agents"]["child"]["held"]["a"], "mark");
    }
    let mut shown = shown::open(dir.path(), 1).unwrap();
    for n in 0..80 {
        shown.put(&n.to_string(), json!({}));
    }
    assert_eq!(shown.value["agents"].as_object().unwrap().len(), 64);
}
