use super::*;
mod stdin;

#[test]
fn pinned_frames_keep_wire_validation_and_revision_checks() {
    // Use a child test process so parallel tests never inherit feature flags.
    if std::env::var_os("AETHYME_PINNED_FRAME_TEST").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "knowledge_service::transport::tests::pinned_frames_keep_wire_validation_and_revision_checks"])
            .env("AETHYME_PINNED_FRAME_TEST", "1")
            .env("AETHYME_KNOWLEDGE_K6", "1")
            .env("AETHYME_KNOWLEDGE_K4", "1")
            .status().unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let args = json!({"schema_version":1,"operation":"search","revision":"initial","request":"Hello \"world\""});
    for (field, value, expected) in [
        ("revision", json!("obsolete"), "stale"),
        ("collection", json!("private"), "denied"),
        ("request", json!(false), "invalid"),
        ("other", json!(true), "invalid"),
        ("cancelled", json!(true), "cancelled"),
        ("revision", json!("initial"), "partial"),
    ] {
        let mut input = args.clone();
        input[field] = value;
        let frame =
            json!({"id":42,"method":"tools/call","params":{"name":"knowledge","arguments":input}});
        let reply = framed(&root, &frame, false, true).unwrap();
        assert_eq!(reply["id"], 42);
        let result: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(result["status"], expected);
        assert_eq!(
            result["status"],
            handle(&root, &input.to_string(), false)["status"]
        );
    }
    let frame = json!({"id":1,"method":"tools/call","params":{"name":"knowledge","arguments":{"schema_version":1,"operation":"capabilities","request":"x".repeat(65536)}}});
    let reply = rpc(&root, &frame, false).unwrap();
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["status"], "invalid");
}
