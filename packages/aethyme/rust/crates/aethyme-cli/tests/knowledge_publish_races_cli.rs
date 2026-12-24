//! What changes between a preview and its confirmation, and what publish keeps.
use crate::knowledge_delivery_fixture::git;
use crate::knowledge_publish_cli::publish;
use aethyme_graph_storage::knowledge as store;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// A repository with `note` committed and a selection of its lines.
fn repository(note: &str, lines: &[(&str, u32, u32)]) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    let (root, scratch) = (base.join("repo"), base.join("tmp"));
    for dir in [&root.join(".aethyme/knowledge"), &scratch] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(root.join("note.md"), note).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "note.md"]);
    git(&root, &["commit", "-qm", "note"]);
    let documents: Vec<Value> = lines
        .iter()
        .map(|(slug, first, last)| {
            json!({"slug":slug,"title":slug,"language":"en","path":"note.md",
                "kind":"requirement","first":first,"last":last})
        })
        .collect();
    std::fs::write(
        root.join(".aethyme/knowledge/selection.json"),
        json!({"domain":"product","documents":documents}).to_string(),
    )
    .unwrap();
    (host, root, scratch)
}

#[test]
fn anything_that_changes_after_the_preview_refuses_the_confirmation() {
    let (_host, root, scratch) = repository("Alpha rule.\nBeta rule.\n", &[("alpha", 1, 1)]);
    let chosen = root.join(".aethyme/knowledge/selection.json");
    let manifest = root.join(".aethyme/knowledge/manifest.json");
    let preview = || {
        let reply = publish(&root, &scratch, &["--allow-write"]);
        reply["result"]["digest"].as_str().unwrap().to_owned()
    };
    let confirm = |digest: &str| {
        let reply = publish(&root, &scratch, &["--allow-write", "--confirm", digest]);
        reply["status"].as_str().unwrap().to_owned()
    };

    let digest = preview();
    let original = std::fs::read_to_string(&chosen).unwrap();
    std::fs::write(&chosen, format!("{original}\n")).unwrap();
    assert_eq!(confirm(&digest), "stale", "an edited selection");
    std::fs::write(&chosen, &original).unwrap();
    git(&root, &["commit", "-qm", "another", "--allow-empty"]);
    assert_eq!(confirm(&digest), "stale", "another HEAD");
    assert!(!manifest.exists());

    let digest = preview();
    // Another writer holds the catalogue, as an approval being applied does.
    let held = store::writer_lock(&root).unwrap();
    assert_eq!(confirm(&digest), "unavailable");
    assert!(!manifest.exists());
    drop(held);
    assert_eq!(confirm(&digest), "ok");
    assert_eq!(confirm(&digest), "stale", "the second confirmation");

    // An approval lands between the next preview and its confirmation.
    git(&root, &["add", "-f", ".aethyme/knowledge"]);
    git(&root, &["commit", "-qm", "catalogue"]);
    let saved = std::fs::read(&chosen).unwrap();
    let mut selection: Value = serde_json::from_slice(&saved).unwrap();
    let id = selection["documents"][0]["id"].as_str().unwrap().to_owned();
    selection["documents"].as_array_mut().unwrap().push(
        json!({"slug":"beta","title":"beta","language":"en","path":"note.md",
            "first":2,"last":2}),
    );
    std::fs::write(&chosen, selection.to_string()).unwrap();
    let digest = preview();
    let revision = store::load(&root).unwrap().revision;
    let ids = BTreeSet::from([id.clone()]);
    store::approve(&root, &revision, &ids).unwrap();
    let approved = std::fs::read(&manifest).unwrap();
    assert_eq!(confirm(&digest), "stale");
    assert_eq!(std::fs::read(&manifest).unwrap(), approved);
}

#[test]
fn omitted_and_duplicated_records_stay_and_a_linked_catalogue_is_refused() {
    // `tail` ends in a blank line.
    let note = "Alpha rule.\nBeta rule.\nTail rule.\n\n";
    let lines = [("alpha", 1, 1), ("beta", 2, 2), ("tail", 3, 4)];
    let (host, root, scratch) = repository(note, &lines);
    let chosen = root.join(".aethyme/knowledge/selection.json");
    let run = |args: &[&str]| publish(&root, &scratch, args);
    let first = run(&["--allow-write"]);
    let digest = first["result"]["digest"].as_str().unwrap().to_owned();
    let applied = run(&["--allow-write", "--confirm", &digest]);
    let id = |index: usize| {
        let document = &applied["result"]["selection"]["documents"][index];
        document["id"].as_str().unwrap().to_owned()
    };

    // `alpha` is dropped from the selection, `beta` now appears twice elsewhere
    // and `tail` moved.
    let moved = "New.\nBeta rule.\nBeta rule.\nTail rule.\n\n";
    std::fs::write(root.join("note.md"), moved).unwrap();
    git(&root, &["add", "-f", "note.md", ".aethyme/knowledge"]);
    git(&root, &["commit", "-qm", "edit"]);
    let mut selection = applied["result"]["selection"].clone();
    selection["documents"].as_array_mut().unwrap().remove(0);
    selection["documents"][0]["first"] = json!(1);
    selection["documents"][0]["last"] = json!(1);
    std::fs::write(&chosen, selection.to_string()).unwrap();
    let preview = run(&["--allow-write"]);
    let result = &preview["result"];
    assert_eq!(
        result["needs_decision"][0]["id"],
        id(1).as_str(),
        "{preview}"
    );
    assert_eq!(result["needs_decision"][0]["why"], "found more than once");
    assert_eq!(result["moved"][0]["id"], id(2).as_str(), "{preview}");
    assert_eq!(result["moved"][0]["now"], json!([4, 5]));
    let digest = result["digest"].as_str().unwrap().to_owned();
    assert_eq!(
        run(&["--allow-write", "--confirm", &digest])["status"],
        "ok"
    );
    let catalogue = store::load(&root).unwrap();
    for index in [0, 1, 2] {
        assert!(catalogue.entries.contains_key(&id(index)), "record {index}");
    }

    // The catalogue directory replaced by a link to somewhere else.
    let elsewhere = host.path().canonicalize().unwrap().join("elsewhere");
    std::fs::rename(root.join(".aethyme/knowledge"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(".aethyme/knowledge")).unwrap();
    let before = std::fs::read(elsewhere.join("manifest.json")).unwrap();
    assert_ne!(run(&["--allow-write"])["status"], "ok");
    assert_eq!(
        std::fs::read(elsewhere.join("manifest.json")).unwrap(),
        before
    );
}
