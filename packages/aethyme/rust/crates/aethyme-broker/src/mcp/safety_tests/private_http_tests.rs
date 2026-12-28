//! A private HTTP server is bridged only when it listens on loopback as its
//! own process and requires the token; otherwise it is stopped and nothing
//! the agent sent reaches it.

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;

use aethyme_testkit::mcp_http::{
    BIND_ENV, FAKE_SERVER_ENV, TOKEN_ENV, TOKEN_FILE_FLAG_ENV, UNAUTHENTICATED_STATUS_ENV,
};

use super::child_tests::{Host, Run, write, write_executable};
use super::connect_tests::unstartable_argv;

const INITIALIZE: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}\n";

/// A `direct` HTTP entry served by the fake server, behind a script that
/// records its process id and the permissions and text of a token file.
fn fake_server(auth: &str, environment: &[(&str, &str)]) -> Host {
    let host = Host::new();
    // A copy: a test binary built in a broker session worktree is a path the
    // services file rightly refuses.
    let server = host.work.join("fake-http-server");
    std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
    let wrapper = host.work.join("server.sh");
    let root = host.root.display();
    write_executable(
        &wrapper,
        &format!(
            "#!/bin/sh\necho $$ > {root}/pid\nfor word; do last=$word; done\n\
             if [ -f \"$last\" ]; then ls -ld \"${{last%/*}}\" \"$last\" > {root}/modes; cat \"$last\" > {root}/token; fi\n\
             exec {server:?} \"$@\"\n"
        ),
    );
    let mut values = format!("{FAKE_SERVER_ENV}=1\n");
    for (name, value) in environment {
        values.push_str(&format!("{name}='{value}'\n"));
    }
    write(&host.work.join("server.env"), &values);
    let open = if auth == "none" {
        "http_unauthenticated = true\n"
    } else {
        ""
    };
    host.services(&format!(
        "[[servers]]\nname = \"http\"\ntransport = \"http\"\nargv = [{:?}, \
         \"mcp::hub_tests::fake_http_server_process\", \"--exact\", \"--nocapture\"]\n\
         cwd = {:?}\nenv_file = \"server.env\"\nhttp_auth = {auth:?}\n{open}",
        wrapper.display().to_string(),
        host.work.display().to_string(),
    ));
    host
}

fn connect(host: &Host, arguments: &[&str]) -> Run {
    let input = host.root.join("input");
    write(&input, INITIALIZE);
    let mut command = host.command(arguments);
    command.stdin(std::fs::File::open(input).unwrap());
    Run::from(command.output().unwrap())
}

fn server_gone(host: &Host) -> bool {
    let pid: libc::pid_t = std::fs::read_to_string(host.root.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks whether `pid` exists; no signal is sent.
    unsafe { libc::kill(pid, 0) != 0 }
}

fn refused(host: &Host, reason: &str) {
    let run = connect(host, &["connect", "http"]);
    assert_eq!(run.code, Some(3), "{reason}: {}", run.stderr);
    assert_eq!(run.stdout, "", "{reason}: something was bridged");
    let said = format!("the private HTTP server is not used ({reason}");
    assert!(run.stderr.contains(&said), "{}", run.stderr);
    assert!(server_gone(host), "{reason}: the refused server still runs");
}

#[test]
fn a_server_off_loopback_is_stopped_and_not_bridged() {
    refused(&fake_server("none", &[(BIND_ENV, "0.0.0.0")]), "");
}

#[test]
fn a_server_that_ignores_or_does_not_clearly_refuse_the_missing_token_is_stopped() {
    // The token goes to a variable the server never reads.
    refused(
        &fake_server("bearer_env:UNREAD_TOKEN", &[]),
        "token_not_enforced",
    );
    let unclear = [
        (TOKEN_ENV, "its-own"),
        (UNAUTHENTICATED_STATUS_ENV, "404 Not Found"),
    ];
    refused(
        &fake_server("bearer_env:UNREAD_TOKEN", &unclear),
        "token_probe_inconclusive",
    );
}

#[test]
fn a_token_file_is_private_removed_afterwards_and_never_printed() {
    let host = fake_server("bearer_file:--skip", &[(TOKEN_FILE_FLAG_ENV, "--skip")]);
    let run = connect(&host, &["connect", "http"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    assert!(
        run.stderr.contains("private HTTP server listening after "),
        "{}",
        run.stderr
    );
    let reply: serde_json::Value =
        serde_json::from_str(run.stdout.lines().next().unwrap()).unwrap();
    assert!(reply["result"].is_object(), "{reply}");
    let modes = std::fs::read_to_string(host.root.join("modes")).unwrap();
    let modes: Vec<&str> = modes.lines().map(|line| &line[..10]).collect();
    assert_eq!(modes, ["drwx------", "-rw-------"]);
    let token = std::fs::read_to_string(host.root.join("token")).unwrap();
    assert!(token.len() >= 32, "{token}");
    for text in [&run.stdout, &run.stderr, &host.events()] {
        assert!(!text.contains(&token), "the token was printed: {text}");
    }
    let left = std::fs::read_dir(host.root.join("tmp")).unwrap().count();
    assert_eq!(left, 0, "the token directory was left behind");
    assert!(server_gone(&host));
}

#[test]
fn a_private_server_that_never_listens_hands_over_to_the_fallback() {
    let host = Host::new();
    let http = "transport = \"http\"\nhttp_auth = \"bearer_env:MCP_TOKEN\"\n";
    host.services(&format!(
        "[[servers]]\nname = \"exits\"\nargv = [\"/bin/sh\", \"-c\", \"exit 3\"]\n{http}\n\
         [[servers]]\nname = \"unstartable\"\nargv = {}\n{http}",
        unstartable_argv(&host)
    ));
    let run = connect(&host, &["connect", "exits"]);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr.contains("(exited_before_listening:"),
        "{}",
        run.stderr
    );
    let run = connect(&host, &["connect", "unstartable"]);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("aethyme mcp: unstartable: could not start "),
        "{}",
        run.stderr
    );
    let run = connect(&host, &["connect", "exits", "--fallback", "--", "/bin/cat"]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (Some(0), INITIALIZE),
        "{}",
        run.stderr
    );
    assert!(
        host.events().contains("http_private_failed"),
        "{}",
        host.events()
    );
}

#[test]
fn a_session_the_server_forgets_ends_the_connection() {
    let host = fake_server("bearer_env:AETHYME_TEST_FAKE_MCP_TOKEN", &[]);
    let mut command = host.command(&["connect", "http"]);
    command.stdin(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut agent = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap());
    let mut reply_to = |message: &str, id: u64| {
        agent.write_all(message.as_bytes()).unwrap();
        loop {
            let mut line = String::new();
            assert!(
                replies.read_line(&mut line).unwrap() > 0,
                "no reply to {id}"
            );
            let value: Option<serde_json::Value> = serde_json::from_str(&line).ok();
            if let Some(value) = value.filter(|value| value["id"] == id) {
                return value;
            }
        }
    };
    let call = |id: u64, tool: &str| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"{tool}\"}}}}\n"
        )
    };
    assert!(reply_to(INITIALIZE, 1)["result"].is_object());
    reply_to(&call(2, "forget"), 2);
    assert!(reply_to(&call(3, "anything"), 3)["error"].is_object());
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the HTTP session ended (session_expired)"),
        "{stderr}"
    );
    drop(agent);
}
