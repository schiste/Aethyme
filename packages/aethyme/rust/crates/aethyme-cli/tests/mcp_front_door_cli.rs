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
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use aethyme_testkit::aethyme_bin;

const SECRET: &str = "sk-front-door-SECRET-9911";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
    home: PathBuf,
    port: Option<u16>,
}

impl Drop for Fixture {
    /// A front door this test started is stopped with it, a failed
    /// assertion included.
    fn drop(&mut self) {
        if let Some(port) = self.port {
            let port = port.to_string();
            let output = self.run(&["mcp", "front-door", "stop", "--port", &port]);
            drop(output);
        }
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
