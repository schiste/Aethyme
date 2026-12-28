//! `connect` against a hub that refuses, fails or answers badly. The hub is a
//! socket of the test's own, held for as long as the client runs: with nobody
//! listening, `connect` would start this test binary as a hub.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::child_tests::{Host, Run, write, write_executable};
use super::connect_tests::unstartable_argv;
use crate::mcp::hub::HubPaths;

/// Prints what reaches its stdin, so a test sees what the hub path consumed.
const ECHO: &str = "#!/bin/sh\necho private-server\n\
                    while IFS= read -r line; do printf 'got %s\\n' \"$line\"; done\n";
const INPUT: &str = "{\"id\":1,\"method\":\"initialize\"}\nsecond line\n";
const PRIVATE: &str = "private-server\ngot {\"id\":1,\"method\":\"initialize\"}\ngot second line\n";

fn listen(host: &Host) -> (UnixListener, std::path::PathBuf) {
    let directory = host.state.join("mcp/hub");
    std::fs::create_dir_all(&directory).unwrap();
    let paths = HubPaths::new(&directory);
    (UnixListener::bind(&paths.socket).unwrap(), directory)
}

fn line(reader: &mut BufReader<UnixStream>) -> String {
    let mut text = String::new();
    reader.read_line(&mut text).unwrap();
    text
}

/// Serve one client: its hello, then `serve` with the connection. What
/// `serve` returns arrives with the hello.
fn one_client(
    listener: UnixListener,
    serve: impl FnOnce(&mut BufReader<UnixStream>, UnixStream) -> String + Send + 'static,
) -> Receiver<(Value, String)> {
    let (sent, received) = channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let hello: Value = serde_json::from_str(&line(&mut reader)).unwrap();
        let seen = serve(&mut reader, stream);
        sent.send((hello, seen)).unwrap();
    });
    received
}

fn say(stream: &mut UnixStream, message: &Value) {
    stream.write_all(format!("{message}\n").as_bytes()).unwrap();
}

fn shared(host: &Host, argv: &str, extra: &str) {
    host.services(&format!(
        "[[servers]]\nname = \"server\"\nmode = \"shared\"\nargv = {argv}\n{extra}"
    ));
}

fn echo(host: &Host) -> String {
    let script = host.work.join("server.sh");
    write_executable(&script, ECHO);
    format!("[{:?}]", script.display().to_string())
}

fn connect(host: &Host, input: &str) -> Run {
    let input_file = host.root.join("input");
    write(&input_file, input);
    let mut command = host.command(&["connect", "server"]);
    command
        .env("API_TOKEN", "from-caller-9c1d")
        .stdin(std::fs::File::open(input_file).unwrap());
    Run::from(command.output().unwrap())
}

fn received(receiver: &Receiver<(Value, String)>) -> (Value, String) {
    receiver.recv_timeout(Duration::from_secs(60)).unwrap()
}

#[test]
fn a_refusing_hub_leaves_stdin_to_a_private_server() {
    for (answer, reason) in [
        (
            Some(json!({"ok": false, "reason": "sandboxed_peer"})),
            "sandboxed_peer",
        ),
        (Some(json!({"ok": false})), "refused"),
        (None, "hub_no_answer"),
    ] {
        let host = Host::new();
        shared(&host, &echo(&host), "");
        let (listener, _) = listen(&host);
        let seen = one_client(listener, move |_, mut stream| {
            if let Some(answer) = answer {
                say(&mut stream, &answer);
            }
            String::new()
        });
        let run = connect(&host, INPUT);
        assert_eq!(run.stdout, PRIVATE, "{reason}: {}", run.stderr);
        let said = format!("the shared hub is not used ({reason}); starting a private server");
        assert!(run.stderr.contains(&said), "{}", run.stderr);
        assert!(
            host.events().contains(&format!("hub_fallback:{reason}")),
            "{}",
            host.events()
        );
        // What a hub is told: the command and the filtered environment, no
        // other variable of the caller's.
        let (hello, _) = received(&seen);
        assert_eq!(hello["op"], "attach");
        assert_eq!(hello["name"], "server");
        assert!(!hello.to_string().contains("from-caller-9c1d"), "{hello}");
    }
}

#[test]
fn an_initialize_the_hub_does_not_serve_is_replayed_to_a_private_server() {
    for (answer, reason) in [
        (
            Some(json!({"aethyme_hub": "refused", "reason": "protocol_version"})),
            "protocol_version",
        ),
        (Some(json!({"aethyme_hub": "unshareable"})), "unshareable"),
        (None, "no_initialize_answer"),
    ] {
        let host = Host::new();
        shared(&host, &echo(&host), "");
        let (listener, _) = listen(&host);
        let seen = one_client(listener, move |reader, mut stream| {
            say(&mut stream, &json!({"ok": true}));
            let first = line(reader);
            if let Some(answer) = answer {
                say(&mut stream, &answer);
            }
            first
        });
        let run = connect(&host, INPUT);
        assert_eq!(run.code, Some(0), "{reason}: {}", run.stderr);
        assert_eq!(run.stdout, PRIVATE, "{reason}: {}", run.stderr);
        let said = format!("the shared hub cannot serve this client ({reason})");
        assert!(run.stderr.contains(&said), "{}", run.stderr);
        assert_eq!(received(&seen).1, "{\"id\":1,\"method\":\"initialize\"}\n");
    }
}

#[test]
fn a_replay_that_cannot_start_its_server_says_so() {
    let host = Host::new();
    shared(&host, &unstartable_argv(&host), "");
    let (listener, _) = listen(&host);
    let seen = one_client(listener, |reader, mut stream| {
        say(&mut stream, &json!({"ok": true}));
        line(reader)
    });
    let run = connect(&host, INPUT);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr.contains("aethyme mcp: server: could not start "),
        "{}",
        run.stderr
    );
    received(&seen);
}

#[test]
fn an_agent_that_leaves_before_initialize_starts_nothing() {
    let host = Host::new();
    shared(&host, &echo(&host), "");
    let (listener, _) = listen(&host);
    let seen = one_client(listener, |reader, mut stream| {
        say(&mut stream, &json!({"ok": true}));
        line(reader)
    });
    let run = connect(&host, "");
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (Some(0), ""),
        "{}",
        run.stderr
    );
    assert_eq!(received(&seen).1, "");
}

/// The key `connect` will use for the server, as `resolve` reports it.
fn key(host: &Host) -> String {
    let mut command = host.command(&["resolve", "server", "--json"]);
    command.env("API_TOKEN", "from-caller-9c1d");
    Run::from(command.output().unwrap()).json()["key"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_hub_that_must_not_be_used_is_never_connected_to() {
    let unhealthy = Host::new();
    shared(&unhealthy, &echo(&unhealthy), "");
    let (listener, directory) = listen(&unhealthy);
    listener.set_nonblocking(true).unwrap();
    let mark = json!({"until_ms": u64::MAX / 2, "reason": "crashes"});
    write(
        &directory.join(crate::mcp::hub::UNHEALTHY_FILE),
        &json!({ key(&unhealthy): mark }).to_string(),
    );
    let run = connect(&unhealthy, INPUT);
    assert_eq!(run.stdout, PRIVATE, "{}", run.stderr);
    assert!(run.stderr.contains("(unhealthy:crashes)"), "{}", run.stderr);
    assert!(
        listener.accept().is_err(),
        "an unhealthy key reached the hub"
    );

    let binary = Host::new();
    shared(&binary, &echo(&binary), "env_allow = [\"RAW\"]\n");
    let (listener, _) = listen(&binary);
    listener.set_nonblocking(true).unwrap();
    let input = binary.root.join("input");
    write(&input, INPUT);
    let mut command = binary.command(&["connect", "server"]);
    command
        .env(
            "RAW",
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"),
        )
        .stdin(std::fs::File::open(input).unwrap());
    let run = Run::from(command.output().unwrap());
    assert_eq!(run.stdout, PRIVATE, "{}", run.stderr);
    assert!(
        run.stderr.contains("(non_utf8_environment)"),
        "{}",
        run.stderr
    );
    assert!(
        listener.accept().is_err(),
        "a lossy environment reached the hub"
    );
}

#[test]
fn a_socket_path_too_long_for_the_system_means_a_private_server() {
    let mut host = Host::new();
    host.state = host.root.join("s".repeat(120));
    shared(&host, &echo(&host), "");
    let run = connect(&host, INPUT);
    assert_eq!(run.stdout, PRIVATE, "{}", run.stderr);
    assert!(
        run.stderr.contains("(socket_path_too_long)"),
        "{}",
        run.stderr
    );
}

#[test]
fn status_reports_a_hub_only_when_it_is_willing_to_say() {
    let answers = [
        json!({"pid": 4242, "build": "b", "upstreams": [{}, {}], "http_unverifiable": "no_proc"}),
        json!({"ok": false}),
    ];
    for (index, answer) in answers.into_iter().enumerate() {
        let host = Host::new();
        let (listener, _) = listen(&host);
        let seen = one_client(listener, move |_, mut stream| {
            say(&mut stream, &answer);
            String::new()
        });
        let run = host.run(&["status"]);
        assert_eq!(received(&seen).0, json!({"hub": 1, "op": "status"}));
        let expected = if index == 0 {
            "hub: running (pid 4242), 2 upstream(s)\nhub: cannot verify HTTP servers here (no_proc); they run privately\n"
        } else {
            "hub: not running (started by the first shared connect)\n"
        };
        assert!(run.stdout.contains(expected), "{index}: {}", run.stdout);
    }
}

/// A shared HTTP entry whose private server ends at once, and the hub
/// control line `answer` after the hub accepted the attach.
fn http_control(answer: Option<Value>) -> (Host, Run) {
    let host = Host::new();
    shared(
        &host,
        "[\"/bin/sh\", \"-c\", \"exit 3\"]",
        "transport = \"http\"\nhttp_auth = \"bearer_env:MCP_TOKEN\"\n",
    );
    let (listener, _) = listen(&host);
    let seen = one_client(listener, move |reader, mut stream| {
        say(&mut stream, &json!({"ok": true}));
        if let Some(answer) = answer {
            say(&mut stream, &answer);
        }
        // End the answers, but stay until the client has read them.
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        line(reader)
    });
    let run = connect(&host, INPUT);
    let (hello, _) = received(&seen);
    assert_eq!(hello["transport"], "http", "{hello}");
    (host, run)
}

#[test]
fn an_http_hub_answer_that_cannot_be_trusted_is_not_followed() {
    for (answer, reason) in [
        (None, "no_ready_answer"),
        (
            Some(json!({"aethyme_hub": "failed", "reason": "listen_timeout"})),
            "listen_timeout",
        ),
        (Some(json!({"aethyme_hub": "failed"})), "refused"),
        (
            Some(
                json!({"aethyme_hub": "ready", "url": "http://192.0.2.1:9/mcp", "token": "hub-token-55e"}),
            ),
            "invalid_url",
        ),
        (
            Some(json!({"aethyme_hub": "ready", "url": "http://127.0.0.1:9/mcp"})),
            "token_missing",
        ),
    ] {
        let (host, run) = http_control(answer);
        assert_eq!(run.code, Some(6), "{reason}: {}", run.stderr);
        assert_eq!(run.stdout, "");
        let said = format!("the shared hub is not used ({reason})");
        assert!(run.stderr.contains(&said), "{}", run.stderr);
        assert!(
            run.stderr.contains("exited_before_listening"),
            "{}",
            run.stderr
        );
        assert!(!run.stderr.contains("hub-token-55e") && !host.events().contains("hub-token-55e"));
    }
}

#[test]
fn a_shared_http_session_ends_when_the_hub_closes() {
    let host = Host::new();
    shared(
        &host,
        "[\"/bin/sh\"]",
        "transport = \"http\"\nhttp_auth = \"bearer_env:MCP_TOKEN\"\n",
    );
    let (listener, _) = listen(&host);
    // The shared server: it takes the request and never answers.
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/mcp", server.local_addr().unwrap());
    let seen = one_client(listener, move |_, mut stream| {
        say(&mut stream, &json!({"ok": true}));
        say(
            &mut stream,
            &json!({"aethyme_hub": "ready", "url": url, "token": "t"}),
        );
        let (mut request, _) = server.accept().unwrap();
        stream.shutdown(std::net::Shutdown::Both).unwrap();
        // The request stays unanswered until the client is gone.
        let _closed = std::io::Read::read_to_end(&mut request, &mut Vec::new());
        String::new()
    });
    let mut command = host.command(&["connect", "server"]);
    // The agent stays: its stdin is never closed.
    command.stdin(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut agent = child.stdin.take().unwrap();
    // Not `initialize`: the bridge waits for that one before anything else.
    agent
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
        .unwrap();
    let run = Run::from(child.wait_with_output().unwrap());
    drop(agent);
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("the shared HTTP session ended (server_gone)"),
        "{}",
        run.stderr
    );
    let answer: Value = serde_json::from_str(run.stdout.lines().next().unwrap()).unwrap();
    assert_eq!(answer["id"], 1, "{answer}");
    assert!(answer["error"].is_object(), "{answer}");
    assert!(
        host.events().contains("http_session_lost:server_gone"),
        "{}",
        host.events()
    );
    received(&seen);
}
