//! Opt-in end-to-end coverage alongside the original metrics CLI contract.
use super::*;

#[test]
fn metric_window_table_and_json_exclude_future_and_old_releases() {
    let fixture = fixture();
    let broker = open_fixture_repository_broker(&fixture).unwrap();
    let logs = fixture.path().join(".aethyme/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let history = [
        (-7_200_000, "old"),
        (-20_000, "sample"),
        (7_200_000, "future"),
    ]
    .map(|(delta, version)| {
        serde_json::json!({
            "ts":now+delta,"command":"status","exit":0,"duration_ms":5,"aethyme_version":version
        })
        .to_string()
    })
    .join("\n");
    std::fs::write(logs.join("command-metrics.jsonl"), history + "\n").unwrap();
    let run = |format: &str, enabled: bool| {
        let mut command =
            common::broker_cli(CLI, &["metrics", "--window", "1h", "--format", format]);
        command
            .current_dir(fixture.path())
            .env("AETHYME_KNOWLEDGE_M0", if enabled { "1" } else { "0" });
        broker
            .configure_storage_context_for_child(&mut command)
            .unwrap();
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let original: serde_json::Value = serde_json::from_str(&run("json", false)).unwrap();
    assert!(original.get("measurement").is_none());
    assert_eq!(original["commands"][0]["count"], 3);
    let measured: serde_json::Value = serde_json::from_str(&run("json", true)).unwrap();
    assert_eq!(measured["measurement"]["series"]["commands"]["excluded"], 2);
    assert_eq!(measured["commands"][0]["count"], 1);
    assert_eq!(measured["by_release"][0]["aethyme_version"], "sample");
    assert_eq!(measured["failure_reasons"]["window_seconds"], 3600);
    let table = run("table", true);
    assert!(table.contains("commands observed n=1 scanned=3 excluded=2"));
    assert!(table.contains("release \"sample\" calls=1"));
    assert!(!table.contains("release \"future\""));
}
