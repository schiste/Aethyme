//! Read-only check of the user-level agent MCP configs for entries that point
//! into a broker session worktree or at a path that no longer exists.
//!
//! A stdio MCP server entry whose `cwd`, `command` or an absolute `args` path
//! lives inside a session worktree breaks the moment cleanup removes that
//! worktree, and Codex has no MCP reload: every agent must be restarted. This
//! module never writes any of the files it reads.
//!
//! Sources, with a bounded process-local cache keyed by path and file contents:
//! - `~/.codex/config.toml`: `[mcp_servers.<name>]` with `command`, `args`,
//!   `cwd`.
//! - `~/.claude.json`: `mcpServers` at the top level and under
//!   `projects.<path>.mcpServers`.
//! - `<repository root>/.mcp.json`: `mcpServers`.
//!
//! `HOME` is the only home resolution, so tests point it at a temp directory.

use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod advice;
mod broker;
mod cache;
mod check;
mod inspect;
mod parse;

use advice::advice_for;
#[cfg(test)]
use cache::ParseCache;
use cache::load;
use check::check_entry;
pub use inspect::inspect_for_repository;
pub(crate) use inspect::{containers_of, inspect};
use parse::{parse_codex, parse_json};

/// Larger files are skipped, not parsed: `~/.claude.json` is a few MB at most.
const MAX_CONFIG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct McpConfigFinding {
    pub server: String,
    pub config_file: String,
    /// `user`, `repository`, or `project:<path>` for an entry nested under
    /// `projects.<path>` in `~/.claude.json`.
    pub scope: String,
    /// `cwd`, `command`, or `args[<index>]`.
    pub field: String,
    pub path: String,
    pub exists: bool,
    pub inside_session_worktree: bool,
    /// `session <id>` for a session of the repository inspected from, or
    /// `session worktree of repository <key>` for another repository's.
    pub owner: Option<String>,
}

impl McpConfigFinding {
    /// Why the entry is reported, in one clause.
    pub fn problem(&self) -> &'static str {
        match (self.inside_session_worktree, self.exists) {
            (true, true) => "inside a broker session worktree",
            (true, false) => "inside a broker session worktree that no longer exists",
            (false, _) => "does not exist",
        }
    }
}

/// One server entry reduced to the fields this check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ServerEntry {
    name: String,
    scope: String,
    cwd: Option<String>,
    command: Option<String>,
    args: Vec<String>,
}

type Parsed = Arc<Vec<ServerEntry>>;

/// Where the checks look; every field is explicit so tests need no globals.
pub(crate) struct Inputs {
    pub home: Option<PathBuf>,
    pub repository_root: PathBuf,
    /// Directories that hold session worktrees (a keyed container holds one
    /// subdirectory per repository, each holding one directory per session).
    pub containers: Vec<PathBuf>,
    /// Worktree path and id of each session this repository knows.
    pub sessions: Vec<(PathBuf, i64)>,
}

const EVIDENCE_LIMIT: usize = 10;

// A process may inspect many worktrees. Limit retained parses both by
// count and by their source bytes. Never retain the raw configuration.
const MAX_PARSES: usize = 32;

const MAX_CACHED_BYTES: usize = 16 * 1024 * 1024;
const PARSE_IDLE: Duration = Duration::from_secs(60);

type Slot = Arc<OnceLock<Option<Parsed>>>;

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _temp: tempfile::TempDir,
        home: PathBuf,
        repo: PathBuf,
        container: PathBuf,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let repo = root.join("repo");
        let container = root.join("worktrees");
        for dir in [&home, &repo, &container] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        Fixture {
            _temp: temp,
            home,
            repo,
            container,
        }
    }

    fn inputs(fixture: &Fixture, sessions: Vec<(PathBuf, i64)>) -> Inputs {
        Inputs {
            home: Some(fixture.home.clone()),
            repository_root: fixture.repo.clone(),
            containers: vec![fixture.container.clone()],
            sessions,
        }
    }

    #[test]
    fn codex_cwd_inside_a_live_session_worktree_names_the_owning_session() {
        let fixture = fixture();
        let worktree = fixture.container.join("repo-key/my-session");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            fixture.home.join(".codex/config.toml"),
            format!(
                "[mcp_servers.mordor-prod]\ncommand = \"node\"\nargs = [\"server.js\"]\ncwd = \"{}\"\n",
                worktree.display()
            ),
        )
        .unwrap();
        let findings = inspect(&inputs(&fixture, vec![(worktree.clone(), 42)]));
        assert_eq!(findings.len(), 1, "{findings:#?}");
        let finding = &findings[0];
        assert_eq!(finding.server, "mordor-prod");
        assert_eq!(finding.field, "cwd");
        assert!(finding.exists && finding.inside_session_worktree);
        assert_eq!(finding.owner.as_deref(), Some("session 42"));
        assert!(finding.config_file.ends_with(".codex/config.toml"));
    }

    #[test]
    fn removed_worktree_and_foreign_repository_worktree_are_still_recognised() {
        let fixture = fixture();
        let gone = fixture
            .container
            .join("other-repo-key/removed-session/bin/run");
        std::fs::write(
            fixture.home.join(".claude.json"),
            serde_json::json!({
                "mcpServers": {"alpha": {"command": gone, "args": []}},
                "projects": {"/work/p": {"mcpServers": {"beta": {
                    "command": "node", "args": ["--root=/nonexistent/place", "/bin/sh"]}}}}
            })
            .to_string(),
        )
        .unwrap();
        let findings = inspect(&inputs(&fixture, Vec::new()));
        assert_eq!(findings.len(), 2, "{findings:#?}");
        let alpha = findings.iter().find(|f| f.server == "alpha").unwrap();
        assert!(alpha.inside_session_worktree && !alpha.exists);
        assert_eq!(alpha.field, "command");
        assert_eq!(
            alpha.owner.as_deref(),
            Some("session worktree of repository other-repo-key")
        );
        assert_eq!(
            alpha.problem(),
            "inside a broker session worktree that no longer exists"
        );
        let beta = findings.iter().find(|f| f.server == "beta").unwrap();
        assert_eq!(beta.scope, "project:/work/p");
        assert_eq!(beta.field, "args[0]");
        assert_eq!(beta.path, "/nonexistent/place");
        assert!(!beta.inside_session_worktree && !beta.exists);
        assert_eq!(beta.problem(), "does not exist");
    }

    #[test]
    fn advice_is_a_warning_naming_server_file_field_path_and_owner() {
        let fixture = fixture();
        std::fs::write(
            fixture.home.join(".codex/config.toml"),
            "[mcp_servers.prod]\ncommand = \"node\"\ncwd = \"/no/such/dir\"\n",
        )
        .unwrap();
        let findings = inspect(&inputs(&fixture, Vec::new()));
        let advice = advice_for(&findings).unwrap();
        assert_eq!(advice.id, "mcp.config-broken-path");
        assert_eq!(advice.severity, crate::StatusAdviceSeverity::Warning);
        assert!(advice.evidence[0].contains("prod in "));
        assert!(advice.evidence[0].contains("cwd: /no/such/dir does not exist"));
        assert!(advice.commands[0].starts_with("$EDITOR '"));
        assert!(advice_for(&[]).is_none());
    }

    #[test]
    fn healthy_relative_and_url_entries_report_nothing() {
        let fixture = fixture();
        let stable = fixture.repo.join("tools");
        std::fs::create_dir_all(&stable).unwrap();
        std::fs::write(
            fixture.repo.join(".mcp.json"),
            serde_json::json!({"mcpServers": {
                "ok": {"command": "npx", "args": ["-y", "@playwright/mcp@latest"], "cwd": stable},
                "remote": {"type": "http", "url": "https://example.test/mcp"}
            }})
            .to_string(),
        )
        .unwrap();
        assert!(inspect(&inputs(&fixture, Vec::new())).is_empty());
    }

    #[test]
    fn missing_unparsable_and_oversized_sources_are_ignored_and_files_never_written() {
        let fixture = fixture();
        std::fs::write(fixture.home.join(".claude.json"), "{not json").unwrap();
        std::fs::write(fixture.home.join(".codex/config.toml"), "= broken").unwrap();
        let before = std::fs::read(fixture.home.join(".claude.json")).unwrap();
        assert!(inspect(&inputs(&fixture, Vec::new())).is_empty());
        assert_eq!(
            std::fs::read(fixture.home.join(".claude.json")).unwrap(),
            before
        );
        // No HOME at all: only the repository file is consulted.
        let mut no_home = inputs(&fixture, Vec::new());
        no_home.home = None;
        assert!(inspect(&no_home).is_empty());
    }

    #[test]
    fn cache_detects_rewrites_with_identical_size_and_mtime() {
        let fixture = fixture();
        let config = fixture.home.join(".codex/config.toml");
        let text = "[mcp_servers.a]\ncommand = \"/gone/one\"\n";
        std::fs::write(&config, text).unwrap();
        let stamp = config.metadata().unwrap().modified().unwrap();
        let first = load(&config).unwrap();
        let updated = text.replace("/gone/one", "/gone/two");
        assert_eq!(text.len(), updated.len());
        std::fs::write(&config, updated).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&config)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(config.metadata().unwrap().modified().unwrap(), stamp);
        let next = load(&config).unwrap();
        assert_ne!(first[0].command, next[0].command);
        assert_eq!(next[0].command.as_deref(), Some("/gone/two"));
    }

    #[test]
    fn cache_coalesces_by_path_and_content_with_bounded_retention() {
        let now = Instant::now();
        let mut cache = ParseCache::default();
        let path = Path::new("one");
        let first = cache.slot(path, [0; 32], 1, now);
        assert!(Arc::ptr_eq(&first, &cache.slot(path, [0; 32], 1, now)));
        assert!(!Arc::ptr_eq(
            &first,
            &cache.slot(Path::new("two"), [0; 32], 1, now)
        ));
        assert!(!Arc::ptr_eq(
            &first,
            &cache.slot(path, [0; 32], 1, now + PARSE_IDLE)
        ));
        for i in 0..=MAX_PARSES {
            cache.slot(Path::new(&i.to_string()), [0; 32], 1, now);
        }
        assert_eq!(cache.0.len(), MAX_PARSES);
        let full = cache.slot(path, [0; 32], MAX_CACHED_BYTES, now);
        assert_eq!(cache.0.len(), 1);
        assert!(full.set(None).is_ok());
        assert!(!Arc::ptr_eq(
            &full,
            &cache.slot(path, [0; 32], MAX_CACHED_BYTES, now)
        ));
        cache.slot(path, [1; 32], MAX_CACHED_BYTES + 1, now);
        assert!(cache.0.is_empty());
    }

    #[test]
    fn cache_reparses_when_the_file_changes() {
        let fixture = fixture();
        let config = fixture.home.join(".codex/config.toml");
        std::fs::write(&config, "[mcp_servers.a]\ncommand = \"/gone/one\"\n").unwrap();
        let first = inspect(&inputs(&fixture, Vec::new()));
        assert_eq!(first[0].path, "/gone/one");
        std::fs::write(&config, "[mcp_servers.a]\ncommand = \"/gone/two-longer\"\n").unwrap();
        let second = inspect(&inputs(&fixture, Vec::new()));
        assert_eq!(second[0].path, "/gone/two-longer");
    }
}
