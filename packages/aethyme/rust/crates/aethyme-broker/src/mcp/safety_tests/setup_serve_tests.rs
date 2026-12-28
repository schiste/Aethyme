//! `mcp front-door` as a real process: what it serves, what it refuses to
//! start beside, and what it stops.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::Duration;

use aethyme_testkit::mcp_http::{FAKE_SERVER_ENV, TOKEN_ENV, TOKEN_FILE_FLAG_ENV};
use serde_json::json;

use super::child_tests::{Host, Run, write, write_executable};
use super::setup_tests::{refused, succeeded};

/// Kills the front door if a test fails before stopping it.
struct Door {
    child: Child,
    port: u16,
}

impl Drop for Door {
    fn drop(&mut self) {
        let _gone = self.child.kill();
        let _reaped = self.child.wait();
    }
}

/// Blocks SIGTERM before the child starts. The front door blocks it on its own
/// thread and every thread it makes later, which covers the whole real binary;
/// here libtest's main thread exists first and would take the signal.
fn block_sigterm(command: &mut Command) {
    // SAFETY: the closure only makes async-signal-safe calls on a local set.
    unsafe {
        command.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            match libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) {
                0 => Ok(()),
                code => Err(std::io::Error::from_raw_os_error(code)),
            }
        });
    }
}

fn serve(host: &Host) -> Door {
    let port = crate::mcp::http::free_port().unwrap();
    let mut command = host.command(&["front-door", "serve", "--port", &port.to_string()]);
    block_sigterm(&mut command);
    // `start` gives its child its own process group. Without one, the listener
    // check alone refuses this process and hides the command-line check.
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let ready = format!("listening on 127.0.0.1:{port}");
    loop {
        let line = lines.next().expect("the front door ended").unwrap();
        if line.contains(&ready) {
            break;
        }
    }
    // Keep draining, so the front door never blocks on a full pipe.
    std::thread::spawn(move || lines.for_each(drop));
    Door { child, port }
}

fn initialize(door: &Door, server: &str, token: &str) -> (u16, String) {
    let url = format!("http://127.0.0.1:{}/mcp/{server}", door.port);
    let target = crate::mcp::http::parse_url(&url).unwrap();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                      "params": {"protocolVersion": "2025-06-18"}})
    .to_string();
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("Content-Type", "application/json".to_string()),
        ("Accept", "application/json, text/event-stream".to_string()),
        ("Content-Length", body.len().to_string()),
    ];
    let mut response = crate::mcp::http::request(
        &target,
        "POST",
        &headers,
        Some(body.as_bytes()),
        Some(Duration::from_secs(60)),
    )
    .unwrap();
    let mut text = String::new();
    response.body.read_to_string(&mut text).unwrap();
    (response.status, text)
}

/// Shared HTTP entries: one that requires its token, one given a token file,
/// one that ignores the token and one that exits at once. Each fake server
/// records its process id.
fn http_host() -> Host {
    let host = Host::new();
    let server = host.work.join("fake-http-server");
    std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
    let mut services = String::new();
    for (name, auth, extra) in [
        ("good", format!("bearer_env:{TOKEN_ENV}"), String::new()),
        (
            "filed",
            "bearer_file:--skip".to_string(),
            format!("{TOKEN_FILE_FLAG_ENV}=--skip\n"),
        ),
        ("open", "bearer_env:UNREAD_TOKEN".to_string(), String::new()),
    ] {
        let wrapper = host.work.join(format!("{name}.sh"));
        write_executable(
            &wrapper,
            &format!(
                "#!/bin/sh\necho $$ > {}/{name}.pid\nexec {server:?} \"$@\"\n",
                host.root.display()
            ),
        );
        write(
            &host.work.join(format!("{name}.env")),
            &format!("{FAKE_SERVER_ENV}=1\n{extra}"),
        );
        services.push_str(&format!(
            "[[servers]]\nname = \"{name}\"\nmode = \"shared\"\ntransport = \"http\"\n\
             argv = [{:?}, \"mcp::hub_tests::fake_http_server_process\", \"--exact\", \
             \"--nocapture\"]\ncwd = {:?}\nenv_file = \"{name}.env\"\nhttp_auth = {auth:?}\n\n",
            wrapper.display().to_string(),
            host.work.display().to_string(),
        ));
    }
    services.push_str(
        "[[servers]]\nname = \"gone\"\nmode = \"shared\"\ntransport = \"http\"\n\
         argv = [\"/bin/sh\", \"-c\", \"exit 3\"]\nhttp_auth = \"bearer_env:UNREAD_TOKEN\"\n",
    );
    host.services(&services);
    host
}

fn pid(host: &Host, name: &str) -> libc::pid_t {
    std::fs::read_to_string(host.root.join(format!("{name}.pid")))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn upstreams_are_used_only_when_they_enforce_their_token_and_stop_with_the_door() {
    let host = http_host();
    let mut door = serve(&host);
    let token = std::fs::read_to_string(host.state.join("mcp/front-door.token")).unwrap();
    let token = token.trim();

    let (status, body) = initialize(&door, "good", "wrong");
    assert_eq!(status, 401, "{body}");
    assert!(
        !host.root.join("good.pid").exists(),
        "started without a token"
    );

    for name in ["good", "filed"] {
        let (status, body) = initialize(&door, name, token);
        assert_eq!(status, 200, "{name}: {body}");
        assert!(body.contains("\"result\""), "{name}: {body}");
        let first = pid(&host, name);
        // A second session uses the running server.
        assert_eq!(initialize(&door, name, token).0, 200);
        assert_eq!(pid(&host, name), first);
        assert!(alive(first));
    }
    for (name, reason) in [
        ("open", "token_not_enforced"),
        ("gone", "exited_before_listening"),
    ] {
        // The second answer comes from the failure backoff.
        for _ in 0..2 {
            let (status, body) = initialize(&door, name, token);
            assert_eq!(status, 503, "{name}: {body}");
            assert!(body.contains(reason), "{name}: {body}");
        }
    }
    assert!(!alive(pid(&host, "open")), "a refused server still runs");

    let logs: Vec<_> = std::fs::read_dir(host.state.join("mcp/front-door"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!logs.is_empty());
    for log in logs {
        let mode = std::fs::metadata(&log).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{}", log.display());
    }
    let state = host.state.join("mcp/front-door.json");
    assert_eq!(
        std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!host.events().contains(token));

    let (good, filed) = (pid(&host, "good"), pid(&host, "filed"));
    let own = libc::pid_t::try_from(door.child.id()).unwrap();
    // SAFETY: our own child, not yet reaped.
    assert_eq!(unsafe { libc::kill(own, libc::SIGTERM) }, 0);
    assert_eq!(door.child.wait().unwrap().code(), Some(0));
    assert!(!state.exists(), "the state file was left behind");
    assert!(
        !alive(good) && !alive(filed),
        "an upstream outlived the front door"
    );
}

#[test]
fn an_unproven_front_door_is_neither_trusted_signalled_nor_doubled() {
    let host = Host::new();
    let mut door = serve(&host);
    let port = door.port.to_string();
    // This process serves, but its command line is not a front door's.
    refused(
        &host,
        &["front-door", "stop", "--port", &port],
        3,
        "nothing was signalled",
    );
    assert!(door.child.try_wait().unwrap().is_none(), "it was signalled");
    let status = succeeded(&host, &["front-door", "status", "--port", &port, "--json"]).json();
    assert_eq!(status["running"], false, "{status}");
    refused(
        &host,
        &["front-door", "start", "--port", &port],
        3,
        "is held by a process that is not proven to be this user's front door",
    );
    refused(
        &host,
        &["front-door", "serve", "--port", &port],
        3,
        "is already in use",
    );
}

#[test]
fn a_token_others_can_read_stops_serve_and_start() {
    let host = Host::new();
    let token = host.state.join("mcp/front-door.token");
    write(&token, &format!("{}\n", "a".repeat(64)));
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    for command in ["serve", "start"] {
        let run = refused(
            &host,
            &["front-door", command, "--port", "1"],
            3,
            "the front-door token is unusable",
        );
        assert!(!run.stderr.contains(&"a".repeat(64)));
    }
    assert!(!host.state.join("mcp/front-door.json").exists());
}

#[test]
fn a_front_door_that_never_answers_is_given_up_on() {
    let host = Host::new();
    let port = crate::mcp::http::free_port().unwrap().to_string();
    // The child `start` spawns is this test binary, which refuses the
    // arguments and exits.
    let mut command = host.command(&["front-door", "start", "--port", &port]);
    command.env("AETHYME_MCP_FRONT_DOOR_START_WAIT_MS", "200");
    let run = Run::from(command.output().unwrap());
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr.contains("the front door did not answer on port"),
        "{}",
        run.stderr
    );
    assert!(host.state.join("mcp/front-door/serve.log").exists());
}

#[test]
fn the_token_is_shown_only_as_a_path_and_rotation_replaces_it() {
    let host = Host::new();
    let token = host.state.join("mcp/front-door.token");
    assert_eq!(
        succeeded(&host, &["front-door", "token", "path"]).stdout,
        format!("{}\n", token.display())
    );
    let json = succeeded(&host, &["front-door", "token", "path", "--json"]).json();
    assert_eq!(json["path"].as_str(), token.to_str());
    assert!(!token.exists());
    let mut seen = Vec::new();
    for args in [
        &["front-door", "token", "rotate"][..],
        &["front-door", "token", "rotate", "--json"][..],
    ] {
        let run = succeeded(&host, args);
        let value = std::fs::read_to_string(&token).unwrap().trim().to_string();
        assert!(!run.stdout.contains(&value), "the token was printed");
        assert_eq!(
            std::fs::metadata(&token).unwrap().permissions().mode() & 0o777,
            0o600
        );
        seen.push(value);
    }
    assert_ne!(seen[0], seen[1]);
    for (args, message) in [
        (
            &["front-door"][..],
            "use `aethyme mcp front-door start|status|stop|serve|token`",
        ),
        (
            &["front-door", "bogus"][..],
            "unknown front-door command \"bogus\"",
        ),
        (
            &["front-door", "token"][..],
            "use `token path` or `token rotate`",
        ),
        (
            &["front-door", "status", "--bogus"][..],
            "unexpected argument \"--bogus\"",
        ),
        (
            &["front-door", "status", "--port"][..],
            "--port takes a number",
        ),
    ] {
        refused(&host, args, 2, message);
    }
}

#[test]
fn nothing_recorded_means_not_running_and_nothing_signalled() {
    let host = Host::new();
    assert_eq!(
        succeeded(&host, &["front-door", "status", "--port", "1"]).stdout,
        "front door: not running on 127.0.0.1:1 (start it with `aethyme mcp front-door start`)\n"
    );
    refused(
        &host,
        &["front-door", "stop", "--port", "1"],
        3,
        "(no_state_file); nothing was signalled",
    );
}

#[test]
fn a_token_that_cannot_be_written_is_reported() {
    let host = Host::new();
    write(&host.state.join("mcp"), "not a directory\n");
    refused(
        &host,
        &["front-door", "token", "rotate"],
        6,
        "could not write the token",
    );
}
