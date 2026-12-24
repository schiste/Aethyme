//! What another writer could do to a saved preview, and what publish refuses.
use crate::knowledge_delivery_fixture::git;
use crate::knowledge_publish_cli::publish;
use serde_json::{Value, json};

#[test]
fn an_edited_preview_and_a_linked_preview_directory_are_refused() {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    let (root, scratch, elsewhere) = (base.join("repo"), base.join("tmp"), base.join("elsewhere"));
    for dir in [&root.join(".aethyme/knowledge"), &scratch, &elsewhere] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(root.join("note.md"), "Builds wait in one queue.\n").unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "note.md"]);
    git(&root, &["commit", "-qm", "note"]);
    let selection = json!({"domain":"product","documents":[{"slug":"queue",
        "title":"Build queue","language":"en","path":"note.md","first":1,"last":1}]});
    std::fs::write(
        root.join(".aethyme/knowledge/selection.json"),
        selection.to_string(),
    )
    .unwrap();

    let preview = publish(&root, &scratch, &["--allow-write"]);
    let digest = preview["result"]["digest"].as_str().unwrap().to_owned();
    let saved = root.join(format!(".git/aethyme/knowledge-publish/{digest}.json"));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    record["kept"]["selection"]["documents"][0]["title"] = json!("Another title");
    std::fs::write(&saved, record.to_string()).unwrap();
    let confirm = ["--allow-write", "--confirm", &digest];
    assert_eq!(publish(&root, &scratch, &confirm)["status"], "stale");
    assert!(!root.join(".aethyme/knowledge/manifest.json").exists());

    let previews = root.join(".git/aethyme/knowledge-publish");
    std::fs::remove_dir_all(&previews).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &previews).unwrap();
    assert_eq!(
        publish(&root, &scratch, &["--allow-write"])["status"],
        "denied"
    );
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn a_moved_passage_follows_its_text_and_a_changed_one_is_left_and_listed() {
    let host = tempfile::tempdir().unwrap();
    let base = host.path().canonicalize().unwrap();
    let (root, scratch) = (base.join("repo"), base.join("tmp"));
    for dir in [&root.join(".aethyme/knowledge"), &scratch] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let note = root.join("note.md");
    let chosen = root.join(".aethyme/knowledge/selection.json");
    let document = |slug: &str, line: u32| {
        json!({"slug":slug,"title":slug,"language":"en","path":"note.md",
            "first":line,"last":line})
    };
    // Preview, confirm, and commit what was published.
    let publish_all = |message: &str| {
        let preview = publish(&root, &scratch, &["--allow-write"]);
        let digest = preview["result"]["digest"].as_str().unwrap().to_owned();
        let applied = publish(&root, &scratch, &["--allow-write", "--confirm", &digest]);
        assert_eq!(applied["result"]["preview"], false, "{applied}");
        git(&root, &["add", "-f", "note.md", ".aethyme/knowledge"]);
        git(&root, &["commit", "-qm", message]);
        (preview, applied)
    };
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(&note, "Alpha rule.\nBeta rule.\nGamma rule.\n").unwrap();
    git(&root, &["add", "note.md"]);
    git(&root, &["commit", "-qm", "note"]);
    let selection = json!({"domain":"product",
        "documents":[document("alpha", 1), document("beta", 2)]});
    std::fs::write(&chosen, selection.to_string()).unwrap();
    let (_, first) = publish_all("catalogue");

    std::fs::write(&note, "Intro.\nAlpha rule.\nBeta changed.\nGamma rule.\n").unwrap();
    git(&root, &["commit", "-qam", "edit"]);
    let mut selection = first["result"]["selection"].clone();
    let documents = selection["documents"].as_array_mut().unwrap();
    documents.push(document("gamma", 4));
    std::fs::write(&chosen, selection.to_string()).unwrap();
    let alpha = selection["documents"][0]["id"].as_str().unwrap().to_owned();
    let beta = selection["documents"][1]["id"].as_str().unwrap().to_owned();
    let (preview, applied) = publish_all("refresh");

    let result = &preview["result"];
    assert_eq!(result["moved"][0]["id"], alpha.as_str(), "{preview}");
    assert_eq!(result["moved"][0]["now"], json!([2, 2]));
    let held = &result["needs_decision"][0];
    assert_eq!(held["id"], beta.as_str(), "{preview}");
    assert_eq!(held["old"], "Beta rule.");
    assert_eq!(held["new"], "Alpha rule.");
    assert_eq!(applied["result"]["selection"]["documents"][0]["first"], 2);
    let catalogue = aethyme_graph_storage::knowledge::load(&root).unwrap();
    let body = |id: &str| {
        let resource = catalogue.entries[id].resource.as_ref().unwrap();
        resource.editions[0].body.clone()
    };
    assert_eq!(body(&beta), "Beta rule.");
    assert_eq!(catalogue.entries.len(), 4, "a domain and three records");

    // Naming it quotes the lines the selection gives.
    let mut selection = applied["result"]["selection"].clone();
    selection["documents"][1]["first"] = json!(3);
    selection["documents"][1]["last"] = json!(3);
    std::fs::write(&chosen, selection.to_string()).unwrap();
    let named = publish(&root, &scratch, &["--allow-write", "--refresh", &beta]);
    let excerpts = named["result"]["public_excerpts"].as_array().unwrap();
    assert!(
        excerpts
            .iter()
            .any(|e| e["edition"]["body"] == "Beta changed."),
        "{named}"
    );
}
