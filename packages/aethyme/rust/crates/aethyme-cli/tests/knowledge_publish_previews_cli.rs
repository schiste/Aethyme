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
    record["selection"]["documents"][0]["title"] = json!("Another title");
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
