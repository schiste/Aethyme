//! Tests for `repair --front-door`: the rendered entries, idempotence, the
//! masked diff, backups and compare-and-swap, on fixture files in a
//! temporary directory. No real agent configuration is read or written.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::front_door_wiring::{
    FileKind, Files, PLAYWRIGHT_PLUGIN, Wiring, masked_diff, render, run,
};
use super::repair::Locations;

const CODEX: &str = r#"# Codex configuration
model = "gpt-x"

[mcp_servers.chau7]
url = "http://127.0.0.1:63006/mcp"

[mcp_servers.mordor_staging]
env_vars = ["MORDOR_STAGING_API_KEY", "MORDOR_READ_ONLY"]
command = "/Users/me/.hermes/node/bin/node"
args = ["/Users/me/mcp-mordor/current/index.mjs", "--instance", "staging", "--api-key", "SUPERSECRET"]
startup_timeout_sec = 30

[mcp_servers.mordor_staging.env]
MORDOR_X = "hunter2"

[mcp_servers.mordor_prod]
command = "/x/node"
args = ["prod.mjs"]

[plugins."playwright@claude-plugins-official"]
enabled = true
"#;

const CLAUDE: &str = r#"{
  "numStartups": 3,
  "mcpServers": {
    "chau7": {"type": "http", "url": "http://127.0.0.1:63006/mcp", "headers": {"X-Token": "chau7secret"}},
    "mordor_staging": {
      "type": "stdio",
      "command": "/bin/zsh",
      "args": ["-lc", "cd '/x' && exec pnpm exec node --import tsx src/index.ts --instance staging"],
      "env": {"MORDOR_STAGING_API_KEY": "s3cr3t-key"}
    },
    "mordor_prod": {"type": "stdio", "command": "/x/node", "args": ["prod.mjs"]}
  },
  "projects": {
    "/work/a": {"mcpServers": {"mordor_staging": {"type": "stdio", "command": "x"}}}
  }
}
"#;

const SETTINGS: &str = r#"{
  "enabledPlugins": {
    "other@market": true,
    "playwright@claude-plugins-official": true
  },
  "theme": "dark"
}
"#;

fn wiring(servers: &[&str]) -> Wiring {
    Wiring {
        servers: servers.iter().map(ToString::to_string).collect(),
        repo_entry: true,
        replace_plugin_playwright: false,
        port: 47290,
        literal_token: None,
    }
}

fn states(
    changes: &[super::front_door_wiring::Change],
) -> Vec<(String, &'static str, &'static str)> {
    changes
        .iter()
        .map(|change| (change.entry.clone(), change.action, change.state))
        .collect()
}

#[test]
fn codex_entry_becomes_a_url_entry_and_the_stdio_entry_is_kept_as_repo() {
    let (text, changes) = render(FileKind::Codex, CODEX, &wiring(&["mordor_staging"])).unwrap();
    let document: toml_edit::DocumentMut = text.parse().unwrap();
    let servers = &document["mcp_servers"];
    let entry = &servers["mordor_staging"];
    assert_eq!(
        entry["url"].as_str(),
        Some("http://127.0.0.1:47290/mcp/mordor_staging")
    );
    assert_eq!(
        entry["bearer_token_env_var"].as_str(),
        Some("AETHYME_MCP_TOKEN")
    );
    for launch in ["command", "args", "env", "env_vars", "cwd"] {
        assert!(
            entry.get(launch).is_none(),
            "{launch} was removed from the shared entry"
        );
    }
    assert_eq!(
        entry["startup_timeout_sec"].as_integer(),
        Some(30),
        "non-launch keys stay"
    );
    let repo = &servers["mordor_staging-repo"];
    assert_eq!(
        repo["command"].as_str(),
        Some("/Users/me/.hermes/node/bin/node")
    );
    assert_eq!(repo["env_vars"].as_array().unwrap().len(), 2);
    assert_eq!(
        repo["env"]["MORDOR_X"].as_str(),
        Some("hunter2"),
        "the kept entry is verbatim, secrets included"
    );
    assert_eq!(repo["args"].as_array().unwrap().len(), 5);
    // Everything else is byte-for-byte what it was.
    assert!(text.contains("# Codex configuration\nmodel = \"gpt-x\""));
    assert!(
        text.contains("[mcp_servers.mordor_prod]\ncommand = \"/x/node\"\nargs = [\"prod.mjs\"]")
    );
    assert!(text.contains("[mcp_servers.chau7]\nurl = \"http://127.0.0.1:63006/mcp\""));
    assert_eq!(
        states(&changes),
        vec![
            (
                "mordor_staging-repo".to_string(),
                "keep_stdio_entry",
                "would_change"
            ),
            (
                "mordor_staging".to_string(),
                "set_front_door_url",
                "would_change"
            ),
        ]
    );
}

#[test]
fn codex_rendering_is_idempotent() {
    let first = render(FileKind::Codex, CODEX, &wiring(&["mordor_staging"]))
        .unwrap()
        .0;
    let (second, changes) = render(FileKind::Codex, &first, &wiring(&["mordor_staging"])).unwrap();
    assert_eq!(second, first);
    assert!(
        changes.iter().all(|change| change.state == "unchanged"),
        "{changes:?}"
    );
}

#[test]
fn codex_literal_token_uses_http_headers_and_env_mode_does_not() {
    let mut literal = wiring(&["mordor_prod"]);
    literal.literal_token = Some("abc123".into());
    let (text, _) = render(FileKind::Codex, CODEX, &literal).unwrap();
    let document: toml_edit::DocumentMut = text.parse().unwrap();
    let prod = &document["mcp_servers"]["mordor_prod"];
    assert_eq!(
        prod["http_headers"]["Authorization"].as_str(),
        Some("Bearer abc123")
    );
    assert!(prod.get("bearer_token_env_var").is_none());
    let (env_text, _) = render(FileKind::Codex, CODEX, &wiring(&["mordor_prod"])).unwrap();
    assert!(!env_text.contains("abc123"));
}

#[test]
fn an_existing_remote_or_unknown_entry_is_never_replaced() {
    let (text, changes) = render(FileKind::Codex, CODEX, &wiring(&["chau7"])).unwrap();
    assert_eq!(text, CODEX, "another URL entry is left alone");
    assert_eq!(changes[0].reason, Some("existing_remote_entry"));
    let (text, changes) = render(FileKind::ClaudeUser, CLAUDE, &wiring(&["chau7"])).unwrap();
    assert_eq!(text, CLAUDE);
    assert_eq!(changes[0].state, "refused");
}

#[test]
fn a_server_not_in_the_file_is_added_as_a_url_entry_without_a_repo_entry() {
    let (text, changes) = render(FileKind::Codex, CODEX, &wiring(&["brand_new"])).unwrap();
    let document: toml_edit::DocumentMut = text.parse().unwrap();
    assert_eq!(
        document["mcp_servers"]["brand_new"]["url"].as_str(),
        Some("http://127.0.0.1:47290/mcp/brand_new")
    );
    assert!(document["mcp_servers"].get("brand_new-repo").is_none());
    assert_eq!(
        states(&changes),
        vec![(
            "brand_new".to_string(),
            "add_front_door_url",
            "would_change"
        )]
    );
}

#[test]
fn the_playwright_plugin_is_disabled_and_a_user_entry_is_added_in_both_agents() {
    let mut replace = wiring(&[]);
    replace.replace_plugin_playwright = true;
    let (codex, changes) = render(FileKind::Codex, CODEX, &replace).unwrap();
    let document: toml_edit::DocumentMut = codex.parse().unwrap();
    assert_eq!(
        document["plugins"][PLAYWRIGHT_PLUGIN]["enabled"].as_bool(),
        Some(false)
    );
    assert_eq!(
        document["mcp_servers"]["playwright"]["url"].as_str(),
        Some("http://127.0.0.1:47290/mcp/playwright")
    );
    assert!(
        changes
            .iter()
            .any(|change| change.action == "disable_plugin" && change.state == "would_change")
    );
    let (claude, _) = render(FileKind::ClaudeUser, CLAUDE, &replace).unwrap();
    let value: Value = serde_json::from_str(&claude).unwrap();
    assert_eq!(value["mcpServers"]["playwright"]["type"], "http");
    assert_eq!(
        value["mcpServers"]["playwright"]["url"],
        "http://127.0.0.1:47290/mcp/playwright"
    );
    let (settings, _) = render(FileKind::ClaudeSettings, SETTINGS, &replace).unwrap();
    let value: Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(value["enabledPlugins"][PLAYWRIGHT_PLUGIN], false);
    assert_eq!(value["enabledPlugins"]["other@market"], true);
    assert_eq!(value["theme"], "dark");
    assert!(
        settings.contains("\"other@market\": true,\n"),
        "formatting kept: {settings}"
    );
    // Already disabled: nothing to do.
    let (again, changes) = render(FileKind::ClaudeSettings, &settings, &replace).unwrap();
    assert_eq!(again, settings);
    assert_eq!(changes[0].state, "unchanged");
}

#[test]
fn claude_stdio_entry_becomes_http_and_is_kept_verbatim_as_repo() {
    let (text, changes) =
        render(FileKind::ClaudeUser, CLAUDE, &wiring(&["mordor_staging"])).unwrap();
    let after: Value = serde_json::from_str(&text).unwrap();
    let before: Value = serde_json::from_str(CLAUDE).unwrap();
    let entry = &after["mcpServers"]["mordor_staging"];
    assert_eq!(entry["type"], "http");
    assert_eq!(entry["url"], "http://127.0.0.1:47290/mcp/mordor_staging");
    assert_eq!(
        entry["headers"]["Authorization"],
        "Bearer ${AETHYME_MCP_TOKEN}"
    );
    assert!(entry.get("command").is_none());
    assert_eq!(
        after["mcpServers"]["mordor_staging-repo"], before["mcpServers"]["mordor_staging"],
        "the per-agent entry is exactly the old one"
    );
    assert_eq!(
        after["mcpServers"]["mordor_prod"],
        before["mcpServers"]["mordor_prod"]
    );
    assert_eq!(after["projects"], before["projects"]);
    assert!(text.contains("\"numStartups\": 3,"));
    assert!(text.contains(
        "\"mordor_prod\": {\"type\": \"stdio\", \"command\": \"/x/node\", \"args\": [\"prod.mjs\"]}"
    ));
    assert!(
        changes
            .iter()
            .any(|change| change.reason == Some("project_entry_shadows_user_entry"))
    );
    let (again, again_changes) =
        render(FileKind::ClaudeUser, &text, &wiring(&["mordor_staging"])).unwrap();
    assert_eq!(again, text, "idempotent");
    assert!(
        again_changes
            .iter()
            .filter(|change| change.state != "note")
            .all(|change| change.state == "unchanged")
    );
}

#[test]
fn claude_without_mcp_servers_gets_the_section_and_compact_files_stay_compact() {
    let (text, _) = render(FileKind::ClaudeUser, "{\"a\": 1}", &wiring(&["x"])).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["mcpServers"]["x"]["url"],
        "http://127.0.0.1:47290/mcp/x"
    );
    assert!(
        !text.contains('\n'),
        "a one-line file stays one line: {text}"
    );
    let (empty, _) = render(
        FileKind::ClaudeUser,
        "{\"mcpServers\": {}}",
        &wiring(&["x"]),
    )
    .unwrap();
    assert!(serde_json::from_str::<Value>(&empty).is_ok());
    assert!(render(FileKind::ClaudeUser, "{", &wiring(&["x"])).is_err());
    assert!(render(FileKind::ClaudeUser, "[]", &wiring(&["x"])).is_err());
    assert!(render(FileKind::Codex, "[mcp_servers", &wiring(&["x"])).is_err());
}

#[test]
fn the_diff_masks_every_credential_in_the_old_and_new_entries() {
    let mut literal = wiring(&["mordor_staging"]);
    literal.literal_token = Some("TOKENVALUE".into());
    let (codex, _) = render(FileKind::Codex, CODEX, &literal).unwrap();
    let diff = masked_diff(FileKind::Codex, CODEX, &codex, "config.toml");
    assert!(diff.contains("@@"), "{diff}");
    assert!(
        diff.contains("front-door") || diff.contains("47290"),
        "{diff}"
    );
    for secret in ["hunter2", "SUPERSECRET", "TOKENVALUE"] {
        assert!(
            !diff.contains(secret),
            "{secret} leaked into the diff:\n{diff}"
        );
    }
    let (claude, _) = render(FileKind::ClaudeUser, CLAUDE, &literal).unwrap();
    let diff = masked_diff(FileKind::ClaudeUser, CLAUDE, &claude, ".claude.json");
    assert!(diff.contains("47290"), "{diff}");
    for secret in ["s3cr3t-key", "TOKENVALUE", "chau7secret"] {
        assert!(
            !diff.contains(secret),
            "{secret} leaked into the diff:\n{diff}"
        );
    }
    assert_eq!(
        masked_diff(FileKind::Codex, CODEX, CODEX, "x"),
        "",
        "no change, no diff"
    );
}

// --- running against files --------------------------------------------------

struct Fixture {
    home: tempfile::TempDir,
    backups: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::create_dir_all(home.path().join(".claude")).unwrap();
        std::fs::write(home.path().join(".codex/config.toml"), CODEX).unwrap();
        std::fs::write(home.path().join(".claude.json"), CLAUDE).unwrap();
        std::fs::write(home.path().join(".claude/settings.json"), SETTINGS).unwrap();
        for path in [".codex/config.toml", ".claude.json"] {
            std::fs::set_permissions(
                home.path().join(path),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        Self {
            home,
            backups: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.home.path().join(relative)
    }

    fn files(&self) -> Files {
        Files {
            locations: Locations {
                home: Some(self.home.path().to_path_buf()),
                codex: Some(self.path(".codex/config.toml")),
                claude: Some(self.path(".claude.json")),
                project: None,
            },
            claude_settings: Some(self.path(".claude/settings.json")),
        }
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative)).unwrap()
    }

    fn backups(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.backups.path())
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    }
}

fn everything() -> Wiring {
    let mut wiring = wiring(&["mordor_staging"]);
    wiring.replace_plugin_playwright = true;
    wiring
}

#[test]
fn check_shows_the_diff_and_writes_nothing() {
    let fixture = Fixture::new();
    let report = run(
        &everything(),
        &fixture.files(),
        None,
        false,
        fixture.backups.path(),
    );
    assert_eq!(report.mode, "check");
    assert_eq!(report.files.len(), 3);
    assert!(report.changed >= 5);
    assert!(report.files.iter().all(|file| file.state == "scanned"));
    assert!(
        report
            .files
            .iter()
            .all(|file| !file.diff.is_empty() && file.backup.is_none())
    );
    assert_eq!(fixture.read(".codex/config.toml"), CODEX);
    assert_eq!(fixture.read(".claude.json"), CLAUDE);
    assert_eq!(fixture.read(".claude/settings.json"), SETTINGS);
    assert!(fixture.backups().is_empty(), "a check makes no backup");
}

#[test]
fn apply_backs_up_first_writes_exactly_the_check_and_is_then_a_no_op() {
    let fixture = Fixture::new();
    let checked = run(
        &everything(),
        &fixture.files(),
        None,
        false,
        fixture.backups.path(),
    );
    let applied = run(
        &everything(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    assert!(
        applied.files.iter().all(|file| file.state == "repaired"),
        "{:?}",
        applied.files
    );
    for (before, after) in checked.files.iter().zip(&applied.files) {
        assert_eq!(before.diff, after.diff, "apply writes what check showed");
        let backup = after.backup.as_ref().expect("a backup");
        let mode = std::fs::metadata(backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let backups = fixture.backups();
    assert_eq!(backups.len(), 3);
    let originals: Vec<String> = backups
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    for original in [CODEX, CLAUDE, SETTINGS] {
        assert!(
            originals.iter().any(|text| text == original),
            "the original is in a backup"
        );
    }
    assert!(
        fixture
            .read(".codex/config.toml")
            .contains("bearer_token_env_var")
    );
    assert!(fixture.read(".claude.json").contains("\"type\": \"http\""));
    assert!(fixture.read(".claude/settings.json").contains("false"));
    // The file mode is kept.
    let mode = std::fs::metadata(fixture.path(".claude.json"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let again = run(
        &everything(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    assert!(
        again
            .files
            .iter()
            .all(|file| file.state == "scanned" && file.backup.is_none())
    );
    assert_eq!(
        fixture.backups().len(),
        3,
        "an unchanged file is not backed up again"
    );
}

#[test]
fn a_file_that_does_not_parse_is_reported_and_never_written() {
    let fixture = Fixture::new();
    std::fs::write(fixture.path(".claude.json"), "{ not json").unwrap();
    let report = run(
        &everything(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    let claude = report
        .files
        .iter()
        .find(|file| file.file.ends_with(".claude.json"))
        .unwrap();
    assert_eq!(claude.state, "parse_error");
    assert_eq!(fixture.read(".claude.json"), "{ not json");
    // The others were still wired: files are independent.
    assert!(
        fixture
            .read(".codex/config.toml")
            .contains("bearer_token_env_var")
    );
}

#[test]
fn the_agent_filter_and_missing_files_are_respected() {
    let fixture = Fixture::new();
    let only_codex = run(
        &everything(),
        &fixture.files(),
        Some("codex"),
        false,
        fixture.backups.path(),
    );
    assert_eq!(only_codex.files.len(), 1);
    std::fs::remove_file(fixture.path(".claude.json")).unwrap();
    let report = run(
        &everything(),
        &fixture.files(),
        Some("claude"),
        true,
        fixture.backups.path(),
    );
    let missing = report
        .files
        .iter()
        .find(|file| file.file.ends_with(".claude.json"))
        .unwrap();
    assert_eq!(missing.state, "absent");
    assert!(
        !Path::new(&fixture.path(".claude.json")).exists(),
        "an absent file is not created"
    );
}

// --- masking is on by default and hides every value ------------------------

const SENSITIVE_CODEX: &str = r#"[mcp_servers.mordor_staging]
command = "npx"
args = ["-y", "some-mcp@1.2.3", "--header", "Authorization: Bearer LEAKED-BEARER", "-H", "X-Api: LEAKED-HEADER", "-e", "TOKEN=LEAKED-ENV", "--api-key=LEAKED-EQ", "-lc", "curl -u user:LEAKED-SCRIPT https://x"]
[mcp_servers.mordor_staging.env]
A = "LEAKED-ENVVAL"

[mcp_servers.mordor_staging.http_headers]
Authorization = "Bearer LEAKED-HDR"
"#;

const SENSITIVE_CLAUDE: &str = r#"{
  "mcpServers": {
    "mordor_staging": {
      "type": "stdio",
      "command": "/bin/zsh",
      "args": ["-lc", "export K=LEAKED-SCRIPT && exec node x.js", "--flag", "positional-LEAKED", "--k=LEAKED-EQ"],
      "env": {"A": "LEAKED-ENVVAL"}
    }
  }
}
"#;

#[test]
fn the_diff_shows_flag_names_only_and_hides_every_argument_value() {
    for (kind, text) in [
        (FileKind::Codex, SENSITIVE_CODEX),
        (FileKind::ClaudeUser, SENSITIVE_CLAUDE),
    ] {
        let (after, _) = render(kind, text, &wiring(&["mordor_staging"])).unwrap();
        let diff = masked_diff(kind, text, &after, "file");
        assert!(!diff.is_empty());
        assert!(!diff.contains("LEAKED"), "a value leaked:\n{diff}");
        assert!(!diff.contains("user:"), "{diff}");
        assert!(diff.contains("***"), "{diff}");
    }
    // What stays is the shape: flag names and the host.
    let (after, _) = render(
        FileKind::Codex,
        SENSITIVE_CODEX,
        &wiring(&["mordor_staging"]),
    )
    .unwrap();
    let diff = masked_diff(FileKind::Codex, SENSITIVE_CODEX, &after, "file");
    assert!(diff.contains("\"--header\""), "{diff}");
    assert!(diff.contains("\"--api-key=***\""), "{diff}");
    assert!(
        !diff.contains("some-mcp"),
        "positional values are hidden too:\n{diff}"
    );
}

#[test]
fn urls_lose_their_credentials_in_the_diff() {
    let before = "[mcp_servers.u]\nurl = \"https://LEAKED-USER:LEAKED-PASS@example.test/mcp?token=LEAKED-QUERY\"\nauth = \"Bearer LEAKED-BEARER\"\n";
    let after = format!("{before}[x]\ny = 1\n");
    let diff = masked_diff(FileKind::Codex, before, &after, "file");
    assert!(diff.contains("example.test/mcp?***"), "{diff}");
    assert!(!diff.contains("LEAKED"), "{diff}");
    let json_before = r#"{"a": {"url": "https://LEAKED-USER:LEAKED-PASS@example.test/m?t=LEAKED-QUERY", "h": "Bearer LEAKED-B"}}"#;
    let json_after = r#"{"a": {"url": "https://LEAKED-USER:LEAKED-PASS@example.test/m?t=LEAKED-QUERY", "h": "Bearer LEAKED-B"}, "b": 1}"#;
    let diff = masked_diff(FileKind::ClaudeUser, json_before, json_after, "file");
    assert!(diff.contains("example.test/m?***"), "{diff}");
    assert!(!diff.contains("LEAKED"), "{diff}");
}

#[test]
fn masking_unit_cases() {
    use super::front_door_wiring::mask_url_for_tests as mask_url;
    assert_eq!(
        mask_url("https://u:p@h.test:8/a/b?x=1#f"),
        "https://***@h.test:8/a/b?***"
    );
    assert_eq!(
        mask_url("http://127.0.0.1:47290/mcp/x"),
        "http://127.0.0.1:47290/mcp/x"
    );
    assert_eq!(mask_url("https://h.test/a#frag"), "https://h.test/a?***");
    assert_eq!(mask_url("not a url"), "not a url");
}

// --- a literal token never goes into a file others can read -----------------

fn literal() -> Wiring {
    let mut wiring = everything();
    wiring.literal_token = Some("LITERAL-TOKEN-VALUE".into());
    wiring
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_literal_token_is_refused_in_a_file_group_or_others_can_read() {
    let fixture = Fixture::new();
    std::fs::set_permissions(
        fixture.path(".codex/config.toml"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    // Check refuses too: it must not promise a write apply would refuse.
    let checked = run(
        &literal(),
        &fixture.files(),
        None,
        false,
        fixture.backups.path(),
    );
    let codex = checked
        .files
        .iter()
        .find(|file| file.file.ends_with("config.toml"))
        .unwrap();
    assert_eq!(codex.state, "refused_loose_permissions");
    assert!(codex.detail.as_deref().unwrap().contains("chmod 600"));
    let applied = run(
        &literal(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    let codex = applied
        .files
        .iter()
        .find(|file| file.file.ends_with("config.toml"))
        .unwrap();
    assert_eq!(codex.state, "refused_loose_permissions");
    assert_eq!(fixture.read(".codex/config.toml"), CODEX, "nothing written");
    assert!(codex.backup.is_none());
    assert!(
        !applied
            .files
            .iter()
            .any(|file| file.diff.contains("LITERAL-TOKEN-VALUE"))
    );
    // The 0600 Claude file is wired; the refusal is per file.
    assert!(fixture.read(".claude.json").contains("LITERAL-TOKEN-VALUE"));
    assert_eq!(mode(&fixture.path(".claude.json")), 0o600);
    // Fixed by the owner, it applies.
    std::fs::set_permissions(
        fixture.path(".codex/config.toml"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let again = run(
        &literal(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    let codex = again
        .files
        .iter()
        .find(|file| file.file.ends_with("config.toml"))
        .unwrap();
    assert_eq!(codex.state, "repaired");
    assert!(
        fixture
            .read(".codex/config.toml")
            .contains("LITERAL-TOKEN-VALUE")
    );
}

#[test]
fn a_file_that_already_holds_the_token_is_refused_once_it_becomes_readable() {
    let fixture = Fixture::new();
    let applied = run(
        &literal(),
        &fixture.files(),
        None,
        true,
        fixture.backups.path(),
    );
    assert!(applied.files.iter().all(|file| file.state == "repaired"));
    std::fs::set_permissions(
        fixture.path(".claude.json"),
        std::fs::Permissions::from_mode(0o664),
    )
    .unwrap();
    let rerun = run(
        &literal(),
        &fixture.files(),
        None,
        false,
        fixture.backups.path(),
    );
    let claude = rerun
        .files
        .iter()
        .find(|file| file.file.ends_with(".claude.json"))
        .unwrap();
    assert_eq!(
        claude.state, "refused_loose_permissions",
        "no change needed, still unsafe"
    );
    // The env-var form never writes the token, so the mode does not matter.
    let env_fixture = Fixture::new();
    std::fs::set_permissions(
        env_fixture.path(".codex/config.toml"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let env_run = run(
        &everything(),
        &env_fixture.files(),
        None,
        true,
        env_fixture.backups.path(),
    );
    assert!(env_run.files.iter().all(|file| file.state == "repaired"));
}

// --- masking: strict flag names, nested arrays, arrays of tables ------------

#[test]
fn only_a_strict_flag_name_is_shown_and_everything_else_is_masked() {
    use super::front_door_wiring::mask_arg_for_tests as mask;
    let one = |text: &str| mask(&[text]).remove(0);
    assert_eq!(one("--headless"), "--headless");
    assert_eq!(one("-y"), "-y");
    assert_eq!(one("--token=abc"), "--token=***");
    assert_eq!(
        one("--x.y=secret"),
        "***",
        "an odd name hides the whole element"
    );
    assert_eq!(one("--x y=secret"), "***");
    assert_eq!(one("-pSECRET"), "-p***");
    assert_eq!(one("-lc"), "-l***");
    assert_eq!(one("--"), "***");
    assert_eq!(one("-"), "***");
    assert_eq!(one("-1"), "***");
    assert_eq!(one("positional"), "***");
    assert_eq!(one("--9bad"), "***");
    // The element after a secret-like flag is always hidden, even when it
    // looks like a flag.
    assert_eq!(
        mask(&["--token", "--headless", "--ok"]),
        ["--token", "***", "--ok"]
    );
    assert_eq!(
        mask(&["--header", "--x"]),
        ["--header", "--x"],
        "not secret-like: only values are hidden"
    );
}

const NESTED_TOML: &str = r#"[mcp_servers.a]
command = "npx"
args = ["-pLEAKED-P", "--token=LEAKED-T", "--x.y=LEAKED-XY", ["-nested", "LEAKED-N"], { k = "LEAKED-IT" }]
extra = [["https://u:LEAKED-U@h.test/x?q=LEAKED-Q"], { url = "https://u:LEAKED-U2@h.test/y?q=LEAKED-Q2", auth = "Bearer LEAKED-B" }, [["deep Bearer LEAKED-D"]]]

[[mcp_servers.a.tools]]
url = "https://u:LEAKED-U3@h.test/z?q=LEAKED-Q3"
args = ["-sLEAKED-S", "--api-key=LEAKED-K", "bare-LEAKED"]
env = { A = "LEAKED-E" }
note = "Bearer LEAKED-NOTE"

[[mcp_servers.a.tools]]
args = ["--ok"]
"#;

#[test]
fn toml_masking_reaches_nested_arrays_inline_tables_and_arrays_of_tables() {
    use super::front_door_wiring::masked_for_tests as masked;
    let text = masked(FileKind::Codex, NESTED_TOML);
    assert!(!text.contains("LEAKED"), "a value leaked:\n{text}");
    assert!(text.contains("\"-p***\""), "{text}");
    assert!(text.contains("\"--token=***\""), "{text}");
    assert!(text.contains("h.test/x?***"), "{text}");
    assert!(text.contains("h.test/z?***"), "{text}");
    assert!(text.contains("\"--ok\""), "a plain flag stays:\n{text}");
    assert!(
        text.contains("[[mcp_servers.a.tools]]"),
        "structure kept:\n{text}"
    );
}

#[test]
fn json_masking_reaches_nested_arrays_and_objects_the_same_way() {
    use super::front_door_wiring::masked_for_tests as masked;
    let text = masked(
        FileKind::ClaudeUser,
        r#"{"mcpServers": {"a": {
            "args": ["-pLEAKED-P", "--token=LEAKED-T", "--x.y=LEAKED-XY", ["LEAKED-N"], {"k": "LEAKED-O"}],
            "extra": [[{"url": "https://u:LEAKED-U@h.test/x?q=LEAKED-Q"}], "Bearer LEAKED-B"]
        }}}"#,
    );
    assert!(!text.contains("LEAKED"), "a value leaked:\n{text}");
    assert!(
        text.contains("-p***") && text.contains("--token=***"),
        "{text}"
    );
}
