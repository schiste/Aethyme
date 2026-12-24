use super::*;
use std::process::Command;
mod refusals;

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .args([
            "-c",
            "user.name=Reader",
            "-c",
            "user.email=reader@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
}

fn selection() -> Selection {
    serde_json::from_value(json!({"domain":"product","documents":[
 {"slug":"source","title":"Librarian","language":"en","path":"README.md","first":2,"last":2,"references":["rules"]},
 {"slug":"rules","title":"Rules","language":"en","path":"README.md","first":3,"last":3}
 ]})).unwrap()
}

#[test]
#[cfg(unix)]
fn preview_commit_refresh_and_public_read() {
    if std::env::var_os("AETHYME_CURATE_TEST").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "knowledge_service::curate::tests::preview_commit_refresh_and_public_read",
            ])
            .env("AETHYME_CURATE_TEST", "1")
            .env("AETHYME_KNOWLEDGE_K6", "1")
            .env("AETHYME_KNOWLEDGE_K2", "1")
            .env("AETHYME_KNOWLEDGE_K4", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    let file = root.join("README.md");
    std::fs::write(&file, "never select this\nRead only\nBounded\n").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-qm", "fixture"]);
    std::fs::write(&file, "uncommitted\nnever read this\nbad\n").unwrap();
    let snapshot = store::load(&root).unwrap();
    let mut typed = serde_json::to_value(selection()).unwrap();
    typed["subdomains"] = json!([{"slug":"gate","parent":"broker"},{"slug":"broker"}]);
    typed["documents"][1]["kind"] = json!("requirement");
    typed["documents"][1]["home"] = json!("gate");
    typed["documents"][0]["implements"] = json!(["rules"]);
    typed["documents"][0]["references"] = json!([]);
    assert!(
        run(
            &root,
            &snapshot,
            serde_json::from_value(typed.clone()).unwrap(),
            "preview"
        )
        .is_err()
    );
    typed["documents"][0]["kind"] = json!("component");
    for bad in ["evidence", "test", "domain"] {
        let mut invalid = typed.clone();
        invalid["documents"][1]["kind"] = json!(bad);
        assert!(
            run(
                &root,
                &snapshot,
                serde_json::from_value(invalid).unwrap(),
                "preview"
            )
            .is_err()
        );
    }
    let mut cycle = typed.clone();
    cycle["subdomains"][1]["parent"] = json!("gate");
    assert!(
        run(
            &root,
            &snapshot,
            serde_json::from_value(cycle).unwrap(),
            "preview"
        )
        .is_err()
    );
    let p = run(
        &root,
        &snapshot,
        serde_json::from_value(typed).unwrap(),
        "preview",
    )
    .unwrap();
    assert_eq!(store::load(&root).unwrap().revision, "initial");
    assert!(!p.to_string().contains("never"));
    let choice = || serde_json::from_value(p["result"]["selection"].clone()).unwrap();
    let token = p["result"]["candidate_revision"].as_str().unwrap();
    assert_eq!(run(&root, &snapshot, choice(), "wrong"), Err("stale"));
    let result = run(&root, &snapshot, choice(), token).unwrap();
    assert_eq!(result["revision"], token);
    let id = p["result"]["selection"]["documents"][0]["id"]
        .as_str()
        .unwrap();
    let read = |rev: &str, op: &str| {
        handle(
            &root,
            &json!({"schema_version":1,"operation":op,"revision":rev,"request":id}).to_string(),
            false,
        )
    };
    // The file no longer holds the selected line, so its text is withheld.
    let withheld = read(token, "read")["result"]["citations"][0].clone();
    assert_eq!(withheld["source_check"], "changed");
    assert_eq!(withheld["excerpt"], Value::Null);
    let edited = std::fs::read(&file).unwrap();
    std::fs::write(&file, "never select this\nRead only\nBounded\n").unwrap();
    let served = read(token, "read")["result"]["citations"][0].clone();
    assert_eq!(served["source_check"], "current");
    assert_eq!(served["excerpt"], "Read only");
    std::fs::write(&file, edited).unwrap();
    assert_eq!(read(token, "review")["result"]["actions"], json!([]));
    assert_eq!(read(token, "curate")["status"], "invalid");
    assert_eq!(
        read(token, "neighborhood")["result"]["citations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let health = read(token, "health");
    assert_eq!(health["result"]["inventory"]["by_kind"]["requirement"], 1);
    assert_eq!(health["result"]["inventory"]["draft"], 2);
    assert_eq!(health["result"]["inventory"]["source_pinned"], 2);
    assert_eq!(health["result"]["inventory"]["populated_domains"], 2);
    assert_eq!(health["result"]["current"], 0);
    let snapshot = store::load(&root).unwrap();
    assert_eq!(run(&root, &snapshot, choice(), "preview"), Err("unchanged"));
    let compare = || {
        crate::explore::knowledge::maintenance::review_checkout(&root, &["README.md".into()])
            .unwrap()
    };
    assert_eq!(compare()["passages"]["unknown"], 2);
    std::fs::write(&file, "different heading\nRead only\nBounded\n").unwrap();
    git(&root, &["commit", "-qam", "heading"]);
    let unchanged = compare();
    assert_eq!(unchanged["pending"], 0);
    assert_eq!(unchanged["passages"]["unchanged"], 2);
    std::fs::write(&file, "private\nUpdated\nBounded\n").unwrap();
    git(&root, &["commit", "-qam", "update"]);
    let review =
        crate::explore::knowledge::maintenance::review(&root, &["README.md".into()], None).unwrap();
    assert_eq!(review["pending"], 2);
    assert_eq!(review["publication_authorized"], false);
    assert!(!review.to_string().contains("Updated"));
    assert_eq!(review["refresh_previews"].as_array().unwrap().len(), 1);
    let narrow = compare();
    assert_eq!(narrow["pending"], 1);
    assert_eq!(narrow["passages"]["unchanged"], 1);
    let generated = serde_json::from_value(review["refresh_previews"][0].clone()).unwrap();
    let next = run(&root, &snapshot, generated, "preview").unwrap();
    let token2 = next["result"]["candidate_revision"].as_str().unwrap();
    let pinned = serde_json::from_value(next["result"]["selection"].clone()).unwrap();
    run(&root, &snapshot, pinned, token2).unwrap();
    assert_eq!(read(token, "read")["status"], "stale");
    assert_eq!(
        read(token2, "read")["result"]["citations"][0]["excerpt"],
        "Updated"
    );
}

#[test]
fn rejects_unsafe_sources_before_reading() {
    let mut pick = selection();
    for path in [
        "../README.md",
        ".private/a.md",
        "/etc/file.md",
        "x:foo.md",
        "bad.txt",
    ] {
        pick.documents[0].path = path.into();
        assert_eq!(
            source::excerpt(
                Path::new("/missing"),
                "HEAD",
                &pick.documents[0],
                &mut BTreeMap::new()
            ),
            Err("invalid")
        );
    }
}
