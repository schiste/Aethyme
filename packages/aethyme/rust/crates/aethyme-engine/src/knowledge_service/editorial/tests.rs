use super::*;
use std::process::Command;
mod plan;
mod signature;

fn git(root: &Path, args: &[&str]) {
    let result = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success());
}

#[test]
#[cfg(unix)]
fn proposal_confirmation_and_authority() {
    if std::env::var_os("AETHYME_EDIT_TEST").is_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("README.md"), "Public viewport behavior\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "document"]);
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "knowledge_service::editorial::tests::proposal_confirmation_and_authority",
            ])
            .env("AETHYME_EDIT_TEST", "1")
            .env("AETHYME_KNOWLEDGE_K6", "1")
            .env("AETHYME_KNOWLEDGE_K4", "1")
            .env("AETHYME_KNOWLEDGE_K2", "1")
            .env_remove("AETHYME_KNOWLEDGE_SIGNATURE")
            .env("AETHYME_KNOWLEDGE_EDITOR_ROOT", &root)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = std::env::current_dir().unwrap();
    let snap = store::load(&root).unwrap();
    let selection = json!({"domain":"product","documents":[{"slug":"guide","kind":"requirement","title":"Viewport","language":"en","path":"README.md","first":1,"last":1}]});
    let preview = super::super::curate::run(
        &root,
        &snap,
        serde_json::from_value(selection).unwrap(),
        "preview",
    )
    .unwrap();
    let chosen = &preview["result"]["selection"];
    let original = chosen["documents"][0]["id"].as_str().unwrap();
    super::super::curate::run(
        &root,
        &snap,
        serde_json::from_value(chosen.clone()).unwrap(),
        preview["result"]["candidate_revision"].as_str().unwrap(),
    )
    .unwrap();
    let call = |r: Value| handle(&root, &r.to_string(), true);
    let req = |id: &str, edit: Value| json!({"schema_version":1,"operation":"editorial","revision":store::load(&root).unwrap().revision,"request":id,"edit":edit});
    let brief = call(json!({"schema_version":1,"operation":"brief","request":"viewport"}));
    assert_eq!(brief["result"]["followups"][0]["request"], original);
    let next = call(brief["result"]["followups"][0].clone());
    assert_eq!(next["result"]["citations"][0]["id"], original);
    let message = req(
        original,
        json!({"action":"correct","body":"Better guidance","rationale":"Clarifies rotation"}),
    );
    assert_eq!(
        handle(&root, &message.to_string(), false)["status"],
        "denied"
    );
    let draft = call(message);
    assert_eq!(draft["result"]["before"], "Public viewport behavior");
    let id = draft["result"]["id"].as_str().unwrap();
    let confirm = draft["result"]["confirmation"].clone();
    let mut tampered = confirm.clone();
    tampered["edit"]["body"] = json!("Replacement");
    assert_eq!(call(tampered)["status"], "stale");
    assert_eq!(call(confirm.clone())["ok"], true);
    assert_eq!(call(confirm)["status"], "stale");
    assert_eq!(
        call(req("", json!({"action":"pending"})))["result"]["pending"][0]["id"],
        id
    );
    let inspected = call(req(id, json!({"action":"inspect"})));
    assert_eq!(inspected["result"]["body"], "Better guidance");
    assert_eq!(inspected["result"]["actions"][2], "amend");
    assert_eq!(
        call(req(id, json!({"action":"pending"})))["result"]["pending"],
        json!([])
    );
    let amend = json!({"action":"amend","body":"New text","rationale":"Explicit evidence"});
    assert_eq!(call(req(original, amend.clone()))["status"], "denied");
    for action in [
        amend.clone(),
        json!({"action":"submit"}),
        json!({"action":"return"}),
        json!({"action":"submit"}),
    ] {
        let change = call(req(id, action));
        assert_eq!(call(change["result"]["confirmation"].clone())["ok"], true);
    }
    assert_eq!(call(req(id, amend))["status"], "denied");
    let accept = call(req(id, json!({"action":"approve"})));
    assert_eq!(accept["result"]["requires_signature"], true);
    assert_eq!(
        call(accept["result"]["confirmation"].clone())["status"],
        "approval_required"
    );
    let withdraw = call(req(id, json!({"action":"withdraw"})));
    assert_eq!(call(withdraw["result"]["confirmation"].clone())["ok"], true);
    assert_eq!(
        call(req("", json!({"action":"pending"})))["result"]["pending"],
        json!([])
    );
    assert_eq!(
        store::load(&root).unwrap().entries[original]
            .resource
            .as_ref()
            .unwrap()
            .editions[0]
            .body,
        "Public viewport behavior"
    );

    let submit = call(req(original, json!({"action":"submit"})));
    assert_eq!(call(submit["result"]["confirmation"].clone())["ok"], true);
    assert_eq!(
        call(req(original, json!({"action":"approve"})))["status"],
        "denied"
    );
    assert_eq!(
        call(req("", json!({"action":"pending"})))["result"]["pending"][0]["id"],
        original
    );
    let approve = call(req(original, json!({"action":"ratify"})));
    assert_eq!(approve["result"]["requires_signature"], true, "{approve}");
    let confirm = approve["result"]["confirmation"].clone();
    assert_eq!(call(confirm.clone())["status"], "approval_required");
    std::fs::write(root.join("README.md"), "Change after review\n").unwrap();
    assert_eq!(call(confirm)["status"], "stale");
    let back = call(req(original, json!({"action":"return"})));
    assert_eq!(call(back["result"]["confirmation"].clone())["ok"], true);
    assert!(
        !store::load(&root).unwrap().entries[original]
            .resource
            .as_ref()
            .unwrap()
            .authoritative()
    );
}
