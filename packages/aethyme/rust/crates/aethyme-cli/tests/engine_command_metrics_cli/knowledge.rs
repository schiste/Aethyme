use super::*;
use std::io::Write;

#[test]
fn knowledge_log_records_one_redacted_row_per_response() {
    let tmp = fixture();
    let command = |mode: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aethyme"));
        cmd.current_dir(tmp.path())
            .args(["knowledge", mode])
            .env("AETHYME_KNOWLEDGE_K6", "1")
            .env("AETHYME_KNOWLEDGE_K4", "1")
            .env("AETHYME_KNOWLEDGE_M0", "1")
            .stdout(Stdio::piped())
            .stdin(Stdio::piped());
        cmd
    };
    let secret = "DO_NOT_SERIALIZE_TASK_42";
    let off = command("brief")
        .env_remove("AETHYME_KNOWLEDGE_M0")
        .arg(secret)
        .output()
        .unwrap();
    assert!(off.status.success());
    assert!(metric_rows(tmp.path()).is_empty());
    let brief = command("brief").arg(secret).output().unwrap();
    assert!(brief.status.success());
    let mut mcp = command("mcp").spawn().unwrap();
    let mut writer = mcp.stdin.take().unwrap();
    for revision in ["initial", "obsolete"] {
        let frame = serde_json::json!({"jsonrpc":"2.0","id":secret,"method":"tools/call",
        "params":{"name":"knowledge","arguments":{"schema_version":1,"operation":"search","revision":revision,"request":secret}}});
        writeln!(writer, "{frame}").unwrap();
    }
    drop(writer);
    let response = mcp.wait_with_output().unwrap();
    assert!(response.status.success());
    let rows = metric_rows(tmp.path());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["output_bytes"], brief.stdout.len());
    assert_eq!(rows[0]["knowledge_request"]["citations"], 0);
    assert_eq!(rows[0]["knowledge_coverage"]["terminal"], "partial");
    assert_eq!(rows[1]["knowledge_request"]["operation"], "search");
    assert_eq!(rows[2]["knowledge_request"]["status"], "stale");
    assert_eq!(rows[2]["knowledge_coverage"]["terminal"], "refusal");
    for row in rows {
        assert!(!row.to_string().contains(secret));
        assert_eq!(row["knowledge_coverage"]["surface"], "client_delivery");
        assert!(ran_span(&row, "knowledge_service"));
        assert!(row["cpu_ms"]["system"].is_u64());
    }
    assert!(!tmp.path().join(".aethyme/broker.db").exists());
}

/// The repository setting alone records the command: from 0.8.283 to 0.8.297
/// only the variable did, and repositories that use the setting logged nothing.
#[test]
fn the_repository_setting_records_knowledge_commands() {
    let tmp = fixture();
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[knowledge]\nenabled = true\n",
    )
    .unwrap();
    let brief = |variable: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aethyme"));
        command
            .current_dir(tmp.path())
            .args(["knowledge", "brief", "session start"])
            .env_remove("AETHYME_KNOWLEDGE_K6")
            .env_remove("AETHYME_KNOWLEDGE_M0")
            .envs(variable.map(|value| ("AETHYME_KNOWLEDGE_M0", value)));
        assert!(command.output().unwrap().status.success());
    };
    brief(Some("0"));
    assert!(metric_rows(tmp.path()).is_empty());
    brief(None);
    let rows = metric_rows(tmp.path());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["command"], "knowledge.brief");
    assert!(ran_span(&rows[0], "knowledge_service"));
}

/// A brief needs the checkout's identity for the setting, the log and the
/// reader. It asked Git eight times, two thirds of a 90 ms brief.
#[test]
fn a_brief_reads_its_checkout_identity_without_git() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    std::fs::write(
        tmp.path().join(".aethyme/config.toml"),
        "[knowledge]\nenabled = true\n",
    )
    .unwrap();
    let shim = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let log = shim.path().join("calls");
    let git = shim.path().join("git");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
        log.display(),
        real.display()
    );
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let calls = |directory: &Path| {
        std::fs::write(&log, "").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_aethyme"))
            .current_dir(directory)
            .args(["knowledge", "brief", "session start"])
            .env_remove("AETHYME_KNOWLEDGE_K6")
            .env_remove("AETHYME_KNOWLEDGE_M0")
            .env("PATH", format!("{}:{path}", shim.path().display()))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let calls = std::fs::read_to_string(&log).unwrap();
        let identity = ["rev-parse --show-toplevel", "rev-parse --git-common-dir"];
        identity.map(|call| calls.lines().filter(|line| *line == call).count())
    };
    assert_eq!(calls(tmp.path()), [0, 0]);
    // Below the root Git answers, once.
    let [root, common] = calls(&tmp.path().join("src"));
    assert!(root <= 1 && common <= 1, "{root} {common}");
    // Both were recorded: the log is found from the same answers.
    assert_eq!(metric_rows(tmp.path()).len(), 2);
}
