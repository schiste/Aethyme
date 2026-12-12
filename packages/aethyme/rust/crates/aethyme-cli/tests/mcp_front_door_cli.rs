//! The MCP front door through the built router: the token commands, the
//! agent-entry rendering (`repair --front-door`) and a real front door
//! process answering over loopback.
//!
//! Every process gets its own host state directory, home and `PATH`, so no
//! case reads or writes a real agent configuration, the real
//! `<host state>/mcp`, launchd or a real browser server.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use aethyme_testkit::aethyme_bin;

const SECRET: &str = "sk-front-door-SECRET-9911";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
    home: PathBuf,
    port: Option<u16>,
    reaper: Option<ServeReaper>,
}

impl Drop for Fixture {
    /// A front door this test started is stopped with it, a failed
    /// assertion included: `stop`, then the reaper, which kills and waits on
    /// the exact process the state file names.
    fn drop(&mut self) {
        if let Some(port) = self.port {
            let port = port.to_string();
            let output = self.run(&["mcp", "front-door", "stop", "--port", &port]);
            drop(output);
            if let Some(reaper) = self.reaper.as_mut() {
                reaper.reap();
            }
        }
    }
}

/// Stops the one `aethyme mcp front-door serve --port <port>` a test started.
///
/// `front-door start` leaves `serve` in its own session, so nothing else
/// stops it when a test panics, times out or is killed: four of them ran for
/// 5 to 9 hours after their tests. The reaper finds the process by the pid in
/// the state file the server wrote (checking its command line), or, when `start`
/// gave up before the file existed, by the exact command line with this
/// test's own random port; then it sends SIGTERM, waits, falls back to SIGKILL
/// and waits again. A watchdog shell does the same if the test process dies
/// without running destructors (a timeout kill).
struct ServeReaper {
    state_file: PathBuf,
    port: u16,
    watchdog: Option<Child>,
}

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks that the pid exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn command_line(pid: libc::pid_t) -> Option<String> {
    let output = Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

impl ServeReaper {
    /// `state` is the host state directory the server is started with.
    fn arm(state: &std::path::Path, port: u16) -> Self {
        Self::arm_for(state, port, std::process::id())
    }

    /// The watchdog follows `parent`; a test of it passes a stand-in.
    fn arm_for(state: &std::path::Path, port: u16, parent: u32) -> Self {
        let state_file = state.join("mcp/front-door.json");
        // After the parent is gone, wait up to 20 s for the state file (a
        // `start` in flight), then terminate the pid it names, but only if
        // that pid's command line is this port's serve.
        let script = r#"
parent="$1"; file="$2"; want="mcp front-door serve --port $3"
while kill -0 "$parent" 2>/dev/null; do sleep 1; done
n=0
while [ "$n" -lt 20 ]; do
  pid="$(sed -n 's/.*"pid": *\([0-9][0-9]*\).*/\1/p' "$file" 2>/dev/null)"
  if [ -n "$pid" ] && [ "$pid" -gt 1 ]; then
    case "$(ps -o command= -p "$pid" 2>/dev/null)" in
      *"$want") kill -TERM "$pid" 2>/dev/null; sleep 3; kill -KILL "$pid" 2>/dev/null ;;
    esac
    exit 0
  fi
  n=$((n + 1)); sleep 1
done
"#;
        let watchdog = Command::new("/bin/sh")
            .args(["-c", script, "watchdog"])
            .arg(parent.to_string())
            .arg(&state_file)
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Its own group, so disarming ends the shell and its `sleep`s.
            .process_group(0)
            .spawn()
            .ok();
        Self {
            state_file,
            port,
            watchdog,
        }
    }

    fn wanted_suffix(&self) -> String {
        format!("mcp front-door serve --port {}", self.port)
    }

    /// The pid of this port's serve process: the state file's (when its
    /// command line checks out), else a scan for the exact command line.
    fn find(&self) -> Option<libc::pid_t> {
        let suffix = self.wanted_suffix();
        if let Ok(text) = std::fs::read_to_string(&self.state_file) {
            let recorded = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|value| value["pid"].as_i64())
                .and_then(|pid| libc::pid_t::try_from(pid).ok());
            if let Some(pid) = recorded.filter(|pid| *pid > 1)
                && command_line(pid).is_some_and(|line| line.ends_with(&suffix))
            {
                return Some(pid);
            }
        }
        let listing = Command::new("/bin/ps")
            .args(["-axo", "pid=,command="])
            .output()
            .ok()?;
        String::from_utf8_lossy(&listing.stdout)
            .lines()
            .filter_map(|line| line.trim().split_once(' '))
            .filter(|(_, command)| command.trim().ends_with(&suffix))
            .filter(|(_, command)| {
                // `start` launches the canonical path of its own binary.
                let bin = aethyme_bin();
                let canonical = bin.canonicalize().unwrap_or_else(|_| bin.clone());
                command.contains(&*bin.to_string_lossy())
                    || command.contains(&*canonical.to_string_lossy())
            })
            .filter_map(|(pid, _)| pid.parse::<libc::pid_t>().ok())
            .find(|pid| *pid > 1)
    }

    /// Terminates and waits for the serve process, or panics-free gives up
    /// after a few seconds when there is none (it never started).
    fn reap(&mut self) {
        let give_up = Instant::now() + Duration::from_secs(3);
        let pid = loop {
            if let Some(pid) = self.find() {
                break Some(pid);
            }
            if Instant::now() >= give_up {
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if let Some(pid) = pid {
            for (signal, wait) in [(libc::SIGTERM, 5), (libc::SIGKILL, 5)] {
                if !alive(pid) {
                    break;
                }
                // SAFETY: `pid` was matched against this port's own serve
                // command line just above.
                unsafe { libc::kill(pid, signal) };
                let deadline = Instant::now() + Duration::from_secs(wait);
                while alive(pid) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        self.disarm();
    }

    fn disarm(&mut self) {
        if let Some(mut watchdog) = self.watchdog.take() {
            if let Ok(group) = libc::pid_t::try_from(watchdog.id()) {
                // SAFETY: the group is the one this shell leads (process_group(0)).
                unsafe { libc::killpg(group, libc::SIGKILL) };
            }
            drop(watchdog.wait());
        }
    }
}

impl Drop for ServeReaper {
    fn drop(&mut self) {
        self.disarm();
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let fixture = Self {
            state: root.join("state"),
            home: root.join("home"),
            root,
            _dir: dir,
            port: None,
            reaper: None,
        };
        for path in [&fixture.state, &fixture.home, &fixture.home.join(".codex")] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::create_dir_all(fixture.home.join(".claude")).unwrap();
        fixture
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(aethyme_bin())
            .args(args)
            .current_dir(&self.home)
            .env("HOME", &self.home)
            .env("CODEX_HOME", self.home.join(".codex"))
            .env("AETHYME_HOST_STATE_DIR", &self.state)
            .env("AETHYME_HOST_CACHE_DIR", self.root.join("cache"))
            .env("PATH", "/usr/bin:/bin")
            .env_remove("AETHYME_REPO")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn token_path(&self) -> PathBuf {
        self.state.join("mcp/front-door.token")
    }

    fn write_agents(&self) -> (PathBuf, PathBuf, PathBuf) {
        let codex = self.home.join(".codex/config.toml");
        std::fs::write(
            &codex,
            format!(
                "[mcp_servers.mordor_staging]\nenv_vars = [\"MORDOR_STAGING_API_KEY\"]\n\
                 command = \"/usr/bin/node\"\nargs = [\"index.mjs\", \"--instance\", \"staging\"]\n\n\
                 [mcp_servers.mordor_staging.env]\nMORDOR_KEY = \"{SECRET}\"\n\n\
                 [plugins.\"playwright@claude-plugins-official\"]\nenabled = true\n"
            ),
        )
        .unwrap();
        let claude = self.home.join(".claude.json");
        std::fs::write(
            &claude,
            format!(
                "{{\n  \"mcpServers\": {{\n    \"mordor_staging\": {{\n      \"type\": \"stdio\",\n      \
                 \"command\": \"/bin/zsh\",\n      \"args\": [\"-lc\", \"exec node index.js\"],\n      \
                 \"env\": {{\"MORDOR_KEY\": \"{SECRET}\"}}\n    }}\n  }}\n}}\n"
            ),
        )
        .unwrap();
        let settings = self.home.join(".claude/settings.json");
        std::fs::write(
            &settings,
            "{\n  \"enabledPlugins\": {\n    \"playwright@claude-plugins-official\": true\n  }\n}\n",
        )
        .unwrap();
        (codex, claude, settings)
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}\n{}", stdout(output), stderr(output)))
}

#[test]
fn token_path_and_rotate_manage_a_private_file() {
    let fixture = Fixture::new();
    let path = fixture.run(&["mcp", "front-door", "token", "path"]);
    assert!(path.status.success(), "{}", stderr(&path));
    assert_eq!(stdout(&path).trim(), fixture.token_path().to_str().unwrap());
    assert!(!fixture.token_path().exists(), "`path` creates nothing");
    let rotated = fixture.run(&["mcp", "front-door", "token", "rotate", "--json"]);
    assert!(rotated.status.success(), "{}", stderr(&rotated));
    let first = std::fs::read_to_string(fixture.token_path()).unwrap();
    assert_eq!(first.trim().len(), 64);
    let mode = std::fs::metadata(fixture.token_path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert!(
        !stdout(&rotated).contains(first.trim()),
        "rotate never prints the token"
    );
    fixture.run(&["mcp", "front-door", "token", "rotate"]);
    let second = std::fs::read_to_string(fixture.token_path()).unwrap();
    assert_ne!(first, second);
}

#[test]
fn repair_front_door_checks_shows_masked_diffs_and_applies_with_backups() {
    let fixture = Fixture::new();
    let (codex, claude, settings) = fixture.write_agents();
    let before = [&codex, &claude, &settings].map(|path| std::fs::read_to_string(path).unwrap());
    let args = [
        "mcp",
        "repair",
        "--front-door",
        "--server",
        "mordor_staging",
        "--repo-entry",
        "--replace-plugin-playwright",
    ];
    let checked = fixture.run(&args);
    assert!(checked.status.success(), "{}", stderr(&checked));
    let text = stdout(&checked);
    assert!(text.contains("front-door wiring (check)"), "{text}");
    assert!(
        text.contains("+url = \"http://127.0.0.1:47290/mcp/mordor_staging\""),
        "{text}"
    );
    assert!(text.contains("mordor_staging-repo"), "{text}");
    assert!(text.contains("Nothing was written"), "{text}");
    assert!(
        !text.contains(SECRET),
        "credentials never reach the terminal:\n{text}"
    );
    let after_check =
        [&codex, &claude, &settings].map(|path| std::fs::read_to_string(path).unwrap());
    assert_eq!(before, after_check, "--check writes nothing");
    assert!(!fixture.state.join("mcp/repair-backups").exists());
    assert!(
        !fixture.token_path().exists(),
        "env delivery needs no token to check"
    );

    let mut apply_args = args.to_vec();
    apply_args.extend(["--apply", "--json"]);
    let applied = fixture.run(&apply_args);
    assert!(applied.status.success(), "{}", stderr(&applied));
    assert!(!stdout(&applied).contains(SECRET));
    let report = json(&applied);
    assert_eq!(report["schema"], "aethyme.mcp-front-door-wiring/v1");
    assert_eq!(report["mode"], "apply");
    assert!(
        report["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["state"] == "repaired")
    );
    let backups = std::fs::read_dir(fixture.state.join("mcp/repair-backups"))
        .unwrap()
        .count();
    assert_eq!(backups, 3);
    let codex_text = std::fs::read_to_string(&codex).unwrap();
    assert!(codex_text.contains("bearer_token_env_var = \"AETHYME_MCP_TOKEN\""));
    assert!(codex_text.contains("[mcp_servers.mordor_staging-repo]"));
    assert!(
        codex_text.contains(&format!("MORDOR_KEY = \"{SECRET}\"")),
        "the kept entry is verbatim"
    );
    let claude_value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&claude).unwrap()).unwrap();
    assert_eq!(claude_value["mcpServers"]["mordor_staging"]["type"], "http");
    assert_eq!(
        claude_value["mcpServers"]["mordor_staging-repo"]["env"]["MORDOR_KEY"],
        SECRET
    );
    assert_eq!(claude_value["mcpServers"]["playwright"]["type"], "http");
    let settings_value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(
        settings_value["enabledPlugins"]["playwright@claude-plugins-official"],
        false
    );
    assert!(fixture.events().contains("repair-front-door"));
    let again = fixture.run(&apply_args);
    assert!(
        json(&again)["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["state"] == "scanned")
    );
}

#[test]
fn repair_front_door_needs_an_explicit_server_and_refuses_odd_input() {
    let fixture = Fixture::new();
    let none = fixture.run(&["mcp", "repair", "--front-door"]);
    assert_eq!(none.status.code(), Some(2));
    assert!(stderr(&none).contains("--server"), "{}", stderr(&none));
    let odd = fixture.run(&["mcp", "repair", "--front-door", "--server", "bad name"]);
    assert_eq!(odd.status.code(), Some(2));
    let both = fixture.run(&[
        "mcp",
        "repair",
        "--front-door",
        "--server",
        "x",
        "--check",
        "--apply",
    ]);
    assert_eq!(both.status.code(), Some(2));
}

impl Fixture {
    fn events(&self) -> String {
        std::fs::read_to_string(self.state.join("mcp/events.jsonl")).unwrap_or_default()
    }
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("Content-Length: 0\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

#[test]
fn a_real_front_door_starts_on_demand_enforces_the_token_and_stops() {
    let mut fixture = Fixture::new();
    let port = free_port();
    let port_text = port.to_string();
    let services = fixture.state.join("mcp/services.toml");
    std::fs::create_dir_all(services.parent().unwrap()).unwrap();
    std::fs::write(&services, "schema = 1\n").unwrap();

    let status = fixture.run(&[
        "mcp",
        "front-door",
        "status",
        "--port",
        &port_text,
        "--json",
    ]);
    assert_eq!(json(&status)["running"], false);

    fixture.reaper = Some(ServeReaper::arm(&fixture.state, port));
    fixture.port = Some(port);
    let started = fixture.run(&["mcp", "front-door", "start", "--port", &port_text, "--json"]);
    assert!(
        started.status.success(),
        "{}{}",
        stdout(&started),
        stderr(&started)
    );
    assert_eq!(json(&started)["outcome"], "started");
    let again = fixture.run(&["mcp", "front-door", "start", "--port", &port_text, "--json"]);
    assert_eq!(
        json(&again)["outcome"],
        "already_running",
        "start is idempotent"
    );

    let token = std::fs::read_to_string(fixture.token_path())
        .unwrap()
        .trim()
        .to_string();
    let mode = std::fs::metadata(fixture.token_path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(http(port, "POST", "/mcp/anything", None, &[]).0, 401);
    assert_eq!(
        http(port, "POST", "/mcp/anything", Some(&"0".repeat(64)), &[]).0,
        401
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/mcp/anything",
            Some(&token),
            &[("Origin", "http://x")]
        )
        .0,
        403
    );
    assert_eq!(
        http(port, "POST", "/mcp/anything", Some(&token), &[]).0,
        404,
        "not in the trusted set"
    );
    let live = http(port, "GET", "/front-door/status", Some(&token), &[]);
    assert_eq!(live.0, 200);
    assert!(live.1.contains("\"auth_refused\":2"), "{}", live.1);

    let listed = fixture.run(&[
        "mcp",
        "front-door",
        "status",
        "--port",
        &port_text,
        "--json",
    ]);
    assert_eq!(json(&listed)["running"], true);
    assert!(
        !stdout(&listed).contains(&token),
        "status never prints the token"
    );
    let stopped = fixture.run(&["mcp", "front-door", "stop", "--port", &port_text, "--json"]);
    assert!(stopped.status.success(), "{}", stderr(&stopped));
    fixture.port = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(),
        "the port is released"
    );
}

/// The pid of the serve process a test started, from its state file.
fn serve_pid(fixture: &Fixture) -> libc::pid_t {
    let text = std::fs::read_to_string(fixture.state.join("mcp/front-door.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    libc::pid_t::try_from(value["pid"].as_i64().unwrap()).unwrap()
}

fn port_is_closed(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err()
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

/// A test that panics after starting a front door leaves no process behind:
/// the fixture's drop stops it while the panic unwinds.
#[test]
fn a_panicking_test_leaves_no_front_door_behind() {
    let port = free_port();
    let seen = std::cell::Cell::new(None);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut fixture = Fixture::new();
        fixture.reaper = Some(ServeReaper::arm(&fixture.state, port));
        fixture.port = Some(port);
        let started = fixture.run(&[
            "mcp",
            "front-door",
            "start",
            "--port",
            &port.to_string(),
            "--json",
        ]);
        assert!(started.status.success(), "{}", stderr(&started));
        seen.set(Some(serve_pid(&fixture)));
        panic!("the test fails after the front door is up");
    }));
    assert!(outcome.is_err());
    let pid = seen.get().expect("the front door started");
    assert!(!alive(pid), "pid {pid} is still running after the unwind");
    assert!(port_is_closed(port), "port {port} is still listening");
}

/// The reaper stops a front door even when the plain `stop` cannot: with
/// the state file gone, `stop` refuses, and the scan by command line finds it.
#[test]
fn the_reaper_finds_a_front_door_whose_state_file_is_gone() {
    let mut fixture = Fixture::new();
    let port = free_port();
    let mut reaper = ServeReaper::arm(&fixture.state, port);
    let started = fixture.run(&[
        "mcp",
        "front-door",
        "start",
        "--port",
        &port.to_string(),
        "--json",
    ]);
    assert!(started.status.success(), "{}", stderr(&started));
    let pid = serve_pid(&fixture);
    std::fs::remove_file(fixture.state.join("mcp/front-door.json")).unwrap();
    fixture.port = None;
    reaper.reap();
    assert!(!alive(pid), "pid {pid} is still running");
    assert!(port_is_closed(port));
}

/// A `start` that gives up waiting must not leave the `serve` it launched
/// behind: on a loaded machine the server finished binding after `start`
/// returned and, owned by nobody, ran for hours. The wait is cut to 1 ms so
/// `start` always times out; the server must then never come up.
#[test]
fn a_start_that_times_out_leaves_no_front_door_behind() {
    let mut fixture = Fixture::new();
    let port = free_port();
    fixture.reaper = Some(ServeReaper::arm(&fixture.state, port));
    fixture.port = Some(port);
    let started = Command::new(aethyme_bin())
        .args(["mcp", "front-door", "start", "--port", &port.to_string()])
        .current_dir(&fixture.home)
        .env("HOME", &fixture.home)
        .env("CODEX_HOME", fixture.home.join(".codex"))
        .env("AETHYME_HOST_STATE_DIR", &fixture.state)
        .env("AETHYME_HOST_CACHE_DIR", fixture.root.join("cache"))
        .env("AETHYME_MCP_FRONT_DOOR_START_WAIT_MS", "1")
        .env("PATH", "/usr/bin:/bin")
        .env_remove("AETHYME_REPO")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!started.status.success(), "{}", stdout(&started));
    let said = format!("{}{}", stdout(&started), stderr(&started));
    assert!(said.contains("did not answer"), "{said}");
    // Without the fix the abandoned `serve` keeps running (and binds as soon
    // as the machine lets it): its process must be gone, and stay so. The
    // pause lets an unfixed server finish exec, so this cannot pass early.
    std::thread::sleep(Duration::from_millis(1500));
    let gone = wait_until(Duration::from_secs(8), || {
        fixture.reaper.as_ref().is_some_and(|r| r.find().is_none())
    });
    let leftover = fixture.reaper.as_ref().and_then(ServeReaper::find);
    assert!(gone, "serve pid {leftover:?} outlived start");
    std::thread::sleep(Duration::from_secs(2));
    assert!(port_is_closed(port), "the abandoned front door came up");
}

/// When the test process is killed (a timeout) no destructor runs; the
/// watchdog notices the parent is gone and stops the front door.
#[test]
fn the_watchdog_stops_a_front_door_when_its_test_is_killed() {
    let mut fixture = Fixture::new();
    let port = free_port();
    let mut stand_in = Command::new("/bin/sleep").arg("300").spawn().unwrap();
    // The safety net for this test itself, should the watchdog fail.
    let mut net = ServeReaper::arm(&fixture.state, port);
    let watchdog = ServeReaper::arm_for(&fixture.state, port, stand_in.id());
    let started = fixture.run(&[
        "mcp",
        "front-door",
        "start",
        "--port",
        &port.to_string(),
        "--json",
    ]);
    assert!(started.status.success(), "{}", stderr(&started));
    let pid = serve_pid(&fixture);
    fixture.port = None;
    assert!(alive(pid));
    stand_in.kill().unwrap();
    stand_in.wait().unwrap();
    let stopped = wait_until(Duration::from_secs(20), || !alive(pid));
    drop(watchdog);
    if !stopped {
        net.reap();
    }
    assert!(stopped, "the watchdog did not stop pid {pid}");
    assert!(port_is_closed(port));
}
