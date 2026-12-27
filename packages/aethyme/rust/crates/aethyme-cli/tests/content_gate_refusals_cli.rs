//! `aethyme content-gate run`: every input it cannot trust blocks publication.

use std::fs;
use std::path::Path;
use std::process::Command;

use aethyme_testkit::{aethyme_bin, tmp_dir};
use serde_json::{Value, json};

/// Run `aethyme content-gate`: exit code and stderr.
fn gate(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
    let output = Command::new(aethyme_bin())
        .arg("content-gate")
        .args(args)
        .current_dir(dir)
        .env_remove("AETHYME_GATE_WORKER_ID")
        .env_remove("AETHYME_CONTENT_GATE_MODE")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn modes_the_host_does_not_allow_are_refused() {
    let temporary = tmp_dir();
    let dir = temporary.path();
    let worker = [("AETHYME_GATE_WORKER_ID", "1")];
    for (args, env, message) in [
        (vec!["run"], &worker[..0], "usage: aethyme content-gate"),
        (
            vec!["walk", "m.json"],
            &worker[..0],
            "usage: aethyme content-gate",
        ),
        (
            vec!["run", "m.json"],
            &worker[..],
            "native uncached gate type",
        ),
        (
            vec!["run-v2", "m.json"],
            &worker[..],
            "forbidden in broker gates",
        ),
        (
            vec!["compare-v2", "m.json"],
            &worker[..],
            "forbidden in broker gates",
        ),
    ] {
        let (code, stderr) = gate(dir, &args, env);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}

#[cfg(unix)]
#[test]
fn an_untrustworthy_manifest_input_or_verdict_blocks() {
    let temporary = tmp_dir();
    let dir = temporary.path();
    for name in ["change", "policy", "options", "article"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let good = json!({
        "change": dir.join("change"),
        "policy": dir.join("policy"),
        "options": dir.join("options"),
        "collection": null,
        "external": null,
        "additional": {},
        "content": {"a": dir.join("article")},
        "validator": ["/bin/sh", "-c", "exit 0"],
        "required_checks": ["x"],
        "env": {"PATH": "/usr/bin:/bin"},
        "timeout_seconds": 5,
    });
    let blocked = |change: &dyn Fn(&mut Value), message: &str| {
        let mut manifest = good.clone();
        change(&mut manifest);
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let (code, stderr) = gate(dir, &["run", "manifest.json"], &[]);
        assert_eq!(code, 2, "{message}: {stderr}");
        assert!(
            stderr.contains(&format!("content gate blocked: {message}")),
            "{message}: {stderr}"
        );
    };
    blocked(&|m| m["extra"] = json!(1), "invalid runner manifest");
    blocked(
        &|m| m["timeout_seconds"] = json!(0),
        "invalid validator or timeout",
    );
    blocked(
        &|m| m["validator"] = json!([]),
        "invalid validator or timeout",
    );
    blocked(
        &|m| m["required_checks"] = json!(["x", "x"]),
        "required_checks must contain distinct nonempty check IDs",
    );
    blocked(
        &|m| m["additional"] = json!({"": dir.join("policy")}),
        "empty additional input name",
    );
    blocked(
        &|m| m["validator"] = json!(["sh"]),
        "validator executable must be an absolute path",
    );
    blocked(
        &|m| m["validator"] = json!([dir]),
        "validator executable is not a regular file",
    );
    blocked(
        &|m| m["validator"] = json!([dir.join("absent")]),
        "cannot stat validator executable",
    );
    blocked(
        &|m| m["policy"] = json!(dir.join("absent")),
        "cannot stat input",
    );
    blocked(&|m| m["policy"] = json!(dir), "input is not a regular file");
    let large = dir.join("large");
    fs::File::create(&large)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    blocked(&|m| m["policy"] = json!(large), "input exceeds size limit");
    blocked(&|_| {}, "validator did not produce verdict");
    let script = |text: &str| json!(["/bin/sh", "-c", text]);
    blocked(
        &|m| m["validator"] = script("mkdir \"$CONTENT_GATE_VERDICT_FILE\""),
        "verdict is not a regular file",
    );
    blocked(
        &|m| m["validator"] = script("exit 2"),
        "validator exited with code 2",
    );
    blocked(
        &|m| m["validator"] = script("exit 7"),
        "validator exited with code 7",
    );
    blocked(
        &|m| m["validator"] = script("kill -9 $$"),
        "validator terminated without an exit code",
    );
    fs::write(dir.join("unrunnable"), "not a program").unwrap();
    blocked(
        &|m| m["validator"] = json!([dir.join("unrunnable")]),
        "validator could not start",
    );
    assert_eq!(fs::read_to_string(dir.join("article")).unwrap(), "article");
}
