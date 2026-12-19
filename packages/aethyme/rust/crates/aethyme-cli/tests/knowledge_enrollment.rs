#![cfg(unix)]
use std::process::Command;

#[test]
fn isolated_private_enrollment_is_create_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    let call = |args: &[&str], k2: &str, k6: &str, success: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .current_dir(root)
            .env("AETHYME_KNOWLEDGE_K6", k6)
            .env("AETHYME_KNOWLEDGE_K2", k2)
            .arg("knowledge")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let enroll = ["enroll", "--allow-write", "product", "queue"];
    let file = root.join(".aethyme/knowledge/manifest.json");
    for (a, b) in [("1", "0"), ("0", "1")] {
        assert_eq!(call(&enroll, a, b, false)["status"], "denied");
    }
    assert_eq!(
        call(&["enroll", "product"], "1", "1", false)["status"],
        "denied"
    );
    assert!(!file.exists());
    let receipt = call(&enroll, "1", "1", true);
    let revision = receipt["revision"].as_str().unwrap();
    let saved = std::fs::read(&file).unwrap();
    assert_eq!(receipt["result"]["visibility"], "private");
    let ids = receipt["result"]["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids[1].as_str().unwrap().starts_with("domain_queue_"));
    assert_eq!(call(&enroll, "1", "1", false)["status"], "stale");
    let mint = |rev: &str, success| {
        call(
            &["mint-id", "--allow-write", rev, "requirement", "limit"],
            "1",
            "1",
            success,
        )
    };
    assert_eq!(mint("initial", false)["status"], "stale");
    let minted = mint(revision, true);
    assert_eq!(minted["result"]["reserved"], false);
    assert!(
        minted["result"]["id"]
            .as_str()
            .unwrap()
            .starts_with("requirement_limit_")
    );
    assert_eq!(std::fs::read(&file).unwrap(), saved);
}
