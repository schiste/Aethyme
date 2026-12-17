//! Exercise the real relay with a disposable stdio server. No browser or user config.
#![cfg(unix)]
use aethyme_testkit::aethyme_bin;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

#[test]
fn same_upstream_across_calls_and_eof_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let script = root.join("chrome-devtools-mcp");
    std::fs::write(
        &script,
        r#"#!/bin/sh
set -eu
echo "$*" > flags
while IFS= read -r message; do
    echo "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"pid\":$$}}"
done
touch stopped
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new(aethyme_bin())
        .current_dir(root)
        .env("HOME", root)
        .env("AETHYME_HOST_STATE_DIR", root.join("host"))
        .args(["mcp", "headless-devtools"])
        .arg(script)
        .arg("10")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut previous = None;
    for method in ["tools/list", "tools/call", "tools/call"] {
        let request = serde_json::json!({"jsonrpc":"2.0","method":method,"id":1});
        writeln!(input, "{request}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        let pid = response["result"]["pid"].as_u64().unwrap();
        assert_eq!(*previous.get_or_insert(pid), pid);
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(root.join("stopped").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("flags")).unwrap().trim(),
        "--headless --isolated --no-usage-statistics --idleTimeout 10s"
    );
}
