//! `mcp trust`: what is refused and records nothing, what is shown (never a
//! secret value), and the typed confirmation on a real terminal.

use std::io::{Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::Stdio;

use super::child_tests::{Host, Run, git, write};

const FILE: &str = ".aethyme/mcp.toml";
const DECLARED: &str = "schema = 1
[[servers]]
name = \"repo-server\"
argv = [\"./server.sh\", \"--label\", \"it's here\", \"\"]
cwd = \".\"
env_file = \"server.env\"
env_allow = [\"API_TOKEN\"]

[[servers]]
name = \"bare\"
argv = [\"./server.sh\"]

[[servers]]
name = \"escapes\"
argv = [\"./server.sh\"]
cwd = \"../outside\"
";

fn repository() -> Host {
    let host = Host::new();
    git(&host.work, &["init", "-q", "-b", "main"]);
    write(&host.work.join(FILE), DECLARED);
    write(
        &host.work.join("server.env"),
        "PASSWORD=from-env-file-7f3a\n",
    );
    host
}

fn trust_file(host: &Host) -> std::path::PathBuf {
    host.state.join("mcp/trusted-repositories.json")
}

fn refusal(host: &Host, args: &[&str], code: i32, reason: &str) -> String {
    let run = host.run(args);
    assert_eq!(run.code, Some(code), "{}\n{}", run.stdout, run.stderr);
    let value = run.json();
    assert_eq!(value["schema"], "aethyme.mcp-error/v1", "{value}");
    assert_eq!(value["code"], reason, "{value}");
    assert!(!trust_file(host).exists(), "{reason} recorded trust");
    value["message"].as_str().unwrap().to_string()
}

#[test]
fn trust_refuses_what_it_cannot_review_and_records_nothing() {
    let host = Host::new();
    let message = refusal(&host, &["trust", "--json"], 3, "not_a_repository");
    assert!(
        message.contains("is not inside a Git checkout"),
        "{message}"
    );

    git(&host.work, &["init", "-q", "-b", "main"]);
    let message = refusal(&host, &["trust", "--json"], 3, "no_repository_file");
    assert!(message.contains(FILE), "{message}");

    std::fs::create_dir_all(host.work.join(".aethyme")).unwrap();
    std::fs::write(host.work.join(FILE), b"schema = 1\n# \xff\n").unwrap();
    let message = refusal(&host, &["trust", "--json"], 3, "invalid_repository_file");
    assert!(message.ends_with("is not UTF-8"), "{message}");

    write(&host.work.join(FILE), DECLARED);
    for half in [
        &["trust", "--digest", "ab", "--json"][..],
        &["trust", "--yes", "--json"],
    ] {
        let message = refusal(&host, half, 2, "usage");
        assert!(message.starts_with("--yes needs --digest"), "{message}");
    }
    let message = refusal(&host, &["trust", "--force", "--json"], 2, "usage");
    assert_eq!(message, "unknown option --force");
    let text = host.run(&["trust", "--repo"]);
    assert_eq!(text.code, Some(2));
    assert_eq!(text.stderr, "aethyme mcp: --repo needs a value\n");
    assert_eq!(text.stdout, "");
}

#[test]
fn trust_needs_somewhere_to_record_and_says_when_it_cannot() {
    let host = repository();
    let mut command = host.command(&["trust", "--json"]);
    command
        .env_remove("AETHYME_HOST_STATE_DIR")
        .env_remove("HOME");
    let run = Run::from(command.output().unwrap());
    assert_eq!(run.code, Some(6), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.json()["code"], "host_state_unavailable");

    let listing = host.run(&["trust", "--json"]);
    let digest = listing.json()["sha256"].as_str().unwrap().to_string();
    // The record's directory cannot be made: a file holds its name.
    write(&host.state.join("mcp"), "in the way");
    let run = host.run(&["trust", "--yes", "--digest", &digest, "--json"]);
    assert_eq!(run.code, Some(6), "{}\n{}", run.stdout, run.stderr);
    let value: serde_json::Value = run.json();
    assert_eq!(value["code"], "trust_not_recorded", "{value}");
}

#[test]
fn trust_shows_every_declaration_and_refusal_but_no_secret_value() {
    let host = repository();
    let elsewhere = host.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut command = host.command(&["trust", "--repo", host.work.to_str().unwrap()]);
    command
        .current_dir(&elsewhere)
        .env("API_TOKEN", "from-caller-9c1d");
    let run = Run::from(command.output().unwrap());
    assert_eq!(run.code, Some(3), "{}", run.stderr);
    let shown = &run.stdout;
    assert!(
        shown.contains("  repo-server\n    argv: ./server.sh --label 'it'\\''s here' ''\n"),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("    cwd: {}\n", host.work.display())),
        "{shown}"
    );
    assert!(
        shown.contains(&format!(
            "    env_file: {}\n",
            host.work.join("server.env").display()
        )),
        "{shown}"
    );
    assert!(
        shown.contains("    env_inherit: default; env_allow: API_TOKEN\n"),
        "{shown}"
    );
    assert!(
        shown.contains(
            "  bare\n    argv: ./server.sh\n    env_inherit: default; env_allow: (none)\n"
        ),
        "{shown}"
    );
    assert!(shown.contains("  refused (never runs): "), "{shown}");
    assert!(shown.contains("[escapes]"), "{shown}");
    assert!(
        run.stderr.contains("no terminal to confirm on"),
        "{}",
        run.stderr
    );
    for secret in ["from-env-file-7f3a", "from-caller-9c1d"] {
        assert!(
            !shown.contains(secret) && !run.stderr.contains(secret),
            "{secret}"
        );
    }
    assert!(!trust_file(&host).exists());
}

/// Run `mcp trust` with a terminal on stdin and stderr, answer its question,
/// and return the exit code, stdout and everything the terminal showed.
fn on_terminal(host: &Host, answer: &str) -> (Option<i32>, String, String) {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: both out-pointers are valid; the name and settings are unused.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: openpty just returned these two descriptors, owned by no one.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let mut command = host.command(&["trust"]);
    command
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    let mut child = command.spawn().unwrap();
    // The command holds the parent's copies of the terminal side.
    drop(command);
    let mut terminal = std::fs::File::from(master);
    let mut shown = Vec::new();
    let mut chunk = [0u8; 256];
    let asked = b"Type yes to confirm: ";
    while !shown.windows(asked.len()).any(|window| window == asked) {
        let read = terminal.read(&mut chunk).unwrap();
        assert!(read > 0, "{}", String::from_utf8_lossy(&shown));
        shown.extend_from_slice(&chunk[..read]);
    }
    terminal.write_all(answer.as_bytes()).unwrap();
    let mut stdout = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    // The end of a terminal reads as an error on Linux.
    while let Ok(read @ 1..) = terminal.read(&mut chunk) {
        shown.extend_from_slice(&chunk[..read]);
    }
    let status = child.wait().unwrap();
    (
        status.code(),
        stdout,
        String::from_utf8_lossy(&shown).into_owned(),
    )
}

#[test]
fn only_a_typed_yes_on_a_terminal_records_trust() {
    let host = repository();
    for answer in ["y\n", "no\n", "\n"] {
        let (code, stdout, shown) = on_terminal(&host, answer);
        assert_eq!(code, Some(3), "{answer:?}: {stdout}\n{shown}");
        assert!(
            shown.contains("not trusted: the confirmation was not given"),
            "{shown}"
        );
        assert!(!trust_file(&host).exists(), "{answer:?} recorded trust");
    }
    let (code, stdout, shown) = on_terminal(&host, "yes\n");
    assert_eq!(code, Some(0), "{stdout}\n{shown}");
    assert!(
        stdout.ends_with(
            "Trusted (terminal). Any change to this file needs `aethyme mcp trust` again.\n"
        ),
        "{stdout}"
    );
    let record = std::fs::read_to_string(trust_file(&host)).unwrap();
    assert!(record.contains("\"approval\": \"terminal\""), "{record}");
}
