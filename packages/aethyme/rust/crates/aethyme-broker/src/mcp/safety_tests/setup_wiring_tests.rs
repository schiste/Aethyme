//! `mcp repair --front-door`: the agent files are written only by `--apply`,
//! after a backup of the exact bytes, and never with a token others can read.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::child_tests::{Host, write};
use super::setup_tests::{backups, read, refused, succeeded};

const CODEX: &str = "# keep me\n[mcp_servers.dev]\ncommand = \"npx\"\n\
                     args = [\"-y\", \"dev-package\"]\nenv = { TOKEN = \"secret-value-88\" }\n";

fn host() -> (Host, PathBuf) {
    let host = Host::new();
    let codex = host.home.join(".codex/config.toml");
    write(&codex, CODEX);
    set_mode(&codex, 0o600);
    (host, codex)
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

const WIRE: &[&str] = &[
    "repair",
    "--front-door",
    "--server",
    "dev",
    "--agent",
    "codex",
];

fn wire<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    [WIRE, extra].concat()
}

#[test]
fn a_usage_error_writes_nothing() {
    let (host, codex) = host();
    for (args, message) in [
        (wire(&["--bogus"]), "unexpected argument \"--bogus\""),
        (wire(&["--server"]), "--server takes a value"),
        (
            wire(&["--port", "0"]),
            "--port takes a number from 1 to 65535",
        ),
        (
            wire(&["--port", "x"]),
            "--port takes a number from 1 to 65535",
        ),
        (
            wire(&["--apply", "--check"]),
            "use --check or --apply, not both",
        ),
        (
            wire(&["--apply", "--agent", "x"]),
            "--agent takes codex or claude",
        ),
        (
            vec!["repair", "--front-door", "--apply"],
            "name at least one --server",
        ),
        (
            wire(&["--apply", "--server", "a b"]),
            "an entry name may use letters",
        ),
    ] {
        refused(&host, &args, 2, message);
    }
    let run = host.run(&wire(&["--json", "--bogus"]));
    assert_eq!(
        (run.code, run.json()["code"].as_str()),
        (Some(2), Some("usage"))
    );
    let mut command = host.command(&wire(&["--apply"]));
    command
        .env_remove("HOME")
        .env_remove("AETHYME_HOST_STATE_DIR");
    let run = super::child_tests::Run::from(command.output().unwrap());
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("the host state directory cannot be resolved")
    );
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert!(backups(&host).is_empty());
}

#[test]
fn a_check_writes_nothing_and_creates_no_token() {
    let (host, codex) = host();
    let run = succeeded(
        &host,
        &wire(&["--literal-token", "--port", "5555", "--repo-entry"]),
    );
    assert!(
        run.stdout.starts_with(
            "front-door wiring (check): endpoint 127.0.0.1:5555, token delivery literal\n"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("\n  dev set_front_door_url: would_change\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("\n  dev-repo keep_stdio_entry: would_change\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("Nothing was written."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("secret-value-88"), "{}", run.stdout);
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert!(!host.state.join("mcp/front-door.token").exists());
    assert!(backups(&host).is_empty());
}

#[test]
fn apply_backs_up_the_exact_bytes_and_a_second_apply_changes_nothing() {
    let (host, codex) = host();
    let run = succeeded(&host, &wire(&["--apply", "--literal-token"]));
    let token = std::fs::read_to_string(host.state.join("mcp/front-door.token")).unwrap();
    let token = token.trim();
    assert!(
        !run.stdout.contains(token) && !run.stderr.contains(token),
        "token printed"
    );
    assert!(!host.events().contains(token));
    assert!(run.stdout.contains("codex "), "{}", run.stdout);
    assert!(run.stdout.contains("\n  backup: "), "{}", run.stdout);
    let saved = backups(&host);
    assert_eq!(saved.len(), 1);
    assert_eq!(read(&saved[0]), CODEX.as_bytes());
    let after = read(&codex);
    assert!(String::from_utf8_lossy(&after).contains(token));
    assert_eq!(
        std::fs::metadata(&codex).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let again = succeeded(&host, &wire(&["--apply", "--literal-token", "--json"])).json();
    assert_eq!(again["changed"], 0, "{again}");
    assert_eq!(read(&codex), after);
    assert_eq!(backups(&host).len(), 1);
}

#[test]
fn a_file_others_can_read_never_gets_the_token() {
    let (host, codex) = host();
    set_mode(&codex, 0o644);
    let run = host.run(&wire(&["--apply", "--literal-token"]));
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .contains("refused_loose_permissions (the file is mode 0644"),
        "{}",
        run.stdout
    );
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert!(backups(&host).is_empty());
}

#[test]
fn an_unusable_token_refuses_before_any_file_is_touched() {
    let (host, codex) = host();
    let token = host.state.join("mcp/front-door.token");
    write(&token, "not a token\n");
    set_mode(&token, 0o600);
    refused(
        &host,
        &wire(&["--apply", "--literal-token"]),
        3,
        "the front-door token is unusable",
    );
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert_eq!(read(&token), b"not a token\n");
    assert!(backups(&host).is_empty());
}

#[test]
fn claude_files_and_the_plugin_are_wired_through_named_paths() {
    let host = Host::new();
    let claude = host.root.join("claude.json");
    let settings = host.root.join("settings.json");
    let original = "{\"mcpServers\": {\"dev\": {\"command\": \"npx\"}}}\n";
    write(&claude, original);
    write(&settings, "{}\n");
    let (claude_path, settings_path) =
        (claude.display().to_string(), settings.display().to_string());
    let args = [
        "repair",
        "--front-door",
        "--server",
        "dev",
        "--agent",
        "claude",
        "--replace-plugin-playwright",
        "--claude-config",
        &claude_path,
        "--claude-settings",
        &settings_path,
        "--apply",
    ];
    let run = succeeded(&host, &args);
    assert!(
        run.stdout.contains("disable_plugin: changed"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("The entries read $AETHYME_MCP_TOKEN"),
        "{}",
        run.stdout
    );
    let saved: Vec<Vec<u8>> = backups(&host).iter().map(|path| read(path)).collect();
    assert!(saved.contains(&original.as_bytes().to_vec()));
    assert!(saved.contains(&b"{}\n".to_vec()));
    assert!(
        String::from_utf8(read(&settings))
            .unwrap()
            .contains("false")
    );
}

#[test]
fn a_file_that_does_not_parse_fails_the_run_and_stays() {
    let (host, codex) = host();
    write(&codex, "[broken\n");
    let run = host.run(&wire(&["--apply"]));
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("parse_error"), "{}", run.stdout);
    assert_eq!(read(&codex), b"[broken\n");
    assert!(backups(&host).is_empty());
}
