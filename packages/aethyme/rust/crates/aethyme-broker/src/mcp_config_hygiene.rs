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

pub(crate) fn inspect(inputs: &Inputs) -> Vec<McpConfigFinding> {
    let _span = crate::phase_telemetry::span("mcp_config_inspect");
    let mut sources: Vec<PathBuf> = Vec::new();
    if let Some(home) = &inputs.home {
        sources.push(home.join(".codex/config.toml"));
        sources.push(home.join(".claude.json"));
    }
    sources.push(inputs.repository_root.join(".mcp.json"));
    let mut findings = Vec::new();
    for file in sources {
        let Some(entries) = load(&file) else { continue };
        for entry in entries.iter() {
            check_entry(inputs, &file, entry, &mut findings);
        }
    }
    crate::phase_telemetry::add("mcp_config_findings", std::time::Duration::ZERO);
    findings
}

/// The environment-resolved form, for callers without a broker open
/// (`aethyme deploy verify`).
pub fn inspect_for_repository(repository_root: &Path) -> Vec<McpConfigFinding> {
    let repo = crate::git::GitRepo::discover(repository_root).ok();
    let common = repo.as_ref().and_then(|repo| repo.git_common_dir().ok());
    let plan =
        crate::broker::lifecycle::plan_worktree_root_for(repository_root, common.as_deref(), None);
    inspect(&Inputs {
        home: std::env::var_os("HOME").map(PathBuf::from),
        repository_root: repository_root.to_path_buf(),
        containers: containers_of(&plan),
        sessions: Vec::new(),
    })
}

/// Every directory a session worktree of any repository on this host can sit
/// under, as far as this repository's root plan can tell.
pub(crate) fn containers_of(plan: &crate::WorktreeRootPlan) -> Vec<PathBuf> {
    let mut containers: Vec<PathBuf> = Vec::new();
    let candidates = [
        plan.root_container.clone(),
        plan.host_state_fallback_root
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
        Some(plan.legacy_fallback_root.clone()),
    ];
    for candidate in candidates.into_iter().flatten() {
        if !containers.contains(&candidate) {
            containers.push(candidate);
        }
    }
    // A layout without a keyed container still places this repository's own
    // worktrees under the preferred root.
    if plan.root_container.is_none()
        && let Some(root) = &plan.preferred_root
        && !containers.contains(root)
    {
        containers.push(root.clone());
    }
    containers
}

impl crate::Broker {
    /// Findings for the user-level and repository MCP configs, with the
    /// sessions this repository knows named as owners.
    pub(crate) fn mcp_config_findings(&self) -> Vec<McpConfigFinding> {
        let Ok(plan) = self.worktree_root_plan() else {
            return Vec::new();
        };
        let sessions = self
            .store_ref()
            .live_sessions()
            .map(|sessions| {
                sessions
                    .into_iter()
                    .map(|session| (PathBuf::from(session.worktree_path), session.id))
                    .collect()
            })
            .unwrap_or_default();
        inspect(&Inputs {
            home: std::env::var_os("HOME").map(PathBuf::from),
            repository_root: self.main_root().to_path_buf(),
            containers: containers_of(&plan),
            sessions,
        })
    }

    /// One warning row naming every broken MCP entry; `None` when none is.
    pub(crate) fn mcp_config_advice(&self) -> Option<crate::StatusAdvice> {
        advice_for(&self.mcp_config_findings())
    }
}

const EVIDENCE_LIMIT: usize = 10;

fn advice_for(findings: &[McpConfigFinding]) -> Option<crate::StatusAdvice> {
    if findings.is_empty() {
        return None;
    }
    let mut servers: Vec<(&str, &str)> = findings
        .iter()
        .map(|finding| (finding.server.as_str(), finding.config_file.as_str()))
        .collect();
    servers.sort_unstable();
    servers.dedup();
    let files: Vec<&str> = servers
        .iter()
        .map(|(_, file)| *file)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let evidence = findings
        .iter()
        .take(EVIDENCE_LIMIT)
        .map(|finding| {
            let owner = finding
                .owner
                .as_deref()
                .map(|owner| format!(" ({owner})"))
                .unwrap_or_default();
            format!(
                "{} in {} [{}] {}: {} {}{owner}",
                finding.server,
                finding.config_file,
                finding.scope,
                finding.field,
                finding.path,
                finding.problem()
            )
        })
        .chain((findings.len() > EVIDENCE_LIMIT).then(|| {
            format!(
                "{} more entries not listed",
                findings.len() - EVIDENCE_LIMIT
            )
        }))
        .collect();
    Some(crate::StatusAdvice {
        id: "mcp.config-broken-path",
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "an agent MCP config entry points into a broker session worktree or at a missing path; the server fails with \"Transport closed\" once that path is removed, and Codex has no MCP reload",
        summary: format!(
            "{} MCP server entr{} in agent configs point into a session worktree or a missing path: point each at a stable checkout, then restart the agents that had it loaded",
            servers.len(),
            if servers.len() == 1 { "y" } else { "ies" }
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: files
            .iter()
            .take(3)
            .map(|file| format!("$EDITOR '{}'", file.replace('\'', "'\\''")))
            .collect(),
    })
}

fn check_entry(
    inputs: &Inputs,
    file: &Path,
    entry: &ServerEntry,
    findings: &mut Vec<McpConfigFinding>,
) {
    let mut fields: Vec<(String, &str)> = Vec::new();
    if let Some(cwd) = &entry.cwd {
        fields.push(("cwd".into(), cwd));
    }
    if let Some(command) = &entry.command {
        fields.push(("command".into(), command));
    }
    for (index, arg) in entry.args.iter().enumerate() {
        fields.push((format!("args[{index}]"), arg));
    }
    for (field, raw) in fields {
        // `--flag=/abs/path` carries its path after the first `=`.
        let value = raw.split_once('=').map_or(raw, |(flag, rest)| {
            if flag.starts_with('-') && rest.starts_with('/') {
                rest
            } else {
                raw
            }
        });
        if !value.starts_with('/') {
            continue;
        }
        let path = Path::new(value);
        let exists = std::fs::symlink_metadata(path).is_ok();
        let location = session_location(inputs, path);
        if !exists || location.is_some() {
            findings.push(McpConfigFinding {
                server: entry.name.clone(),
                config_file: file.display().to_string(),
                scope: entry.scope.clone(),
                field,
                path: value.to_string(),
                exists,
                inside_session_worktree: location.is_some(),
                owner: location.flatten(),
            });
        }
    }
}

/// `Some(owner)` when `path` is inside a session worktree location.
fn session_location(inputs: &Inputs, path: &Path) -> Option<Option<String>> {
    let resolved = resolve_lenient(path);
    for (worktree, id) in &inputs.sessions {
        if inside(path, &resolved, worktree) {
            return Some(Some(format!("session {id}")));
        }
    }
    for container in &inputs.containers {
        if inside(path, &resolved, container) {
            let owner = resolve_lenient(container);
            let key = resolved
                .strip_prefix(&owner)
                .ok()
                .or_else(|| path.strip_prefix(container).ok())
                .and_then(|rest| rest.components().next())
                .map(|part| part.as_os_str().to_string_lossy().into_owned());
            return Some(
                key.filter(|key| !key.is_empty())
                    .map(|key| format!("session worktree of repository {key}")),
            );
        }
    }
    None
}

fn inside(path: &Path, resolved: &Path, root: &Path) -> bool {
    path.starts_with(root) || resolved.starts_with(resolve_lenient(root))
}

/// Canonicalize the longest existing ancestor and re-append the rest, so a
/// removed worktree still compares equal through a symlinked parent.
fn resolve_lenient(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(real) = cursor.canonicalize() {
            return missing.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (cursor.parent(), cursor.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                cursor = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

// A process may inspect many worktrees. Limit retained parses both by
// count and by their source bytes. Never retain the raw configuration.
const MAX_PARSES: usize = 32;
const MAX_CACHED_BYTES: usize = 16 * 1024 * 1024;
const PARSE_IDLE: Duration = Duration::from_secs(60);
type Slot = Arc<OnceLock<Option<Parsed>>>;

struct Entry {
    path: PathBuf,
    digest: [u8; 32],
    bytes: usize,
    last_used: Instant,
    slot: Slot,
}

#[derive(Default)]
struct ParseCache(VecDeque<Entry>);

impl ParseCache {
    fn slot(&mut self, file: &Path, digest: [u8; 32], bytes: usize, now: Instant) -> Slot {
        self.0
            .retain(|entry| now.saturating_duration_since(entry.last_used) < PARSE_IDLE);
        if let Some(i) = self.0.iter().position(|entry| entry.path == file)
            && let Some(mut entry) = self.0.remove(i)
            && entry.digest == digest
            && !matches!(entry.slot.get(), Some(None))
        {
            entry.last_used = now;
            let slot = Arc::clone(&entry.slot);
            self.0.push_back(entry);
            return slot;
        }
        let slot = Slot::default();
        if bytes <= MAX_CACHED_BYTES {
            let mut size = self.0.iter().map(|entry| entry.bytes).sum::<usize>() + bytes;
            while self.0.len() >= MAX_PARSES || size > MAX_CACHED_BYTES {
                let Some(entry) = self.0.pop_front() else {
                    break;
                };
                size -= entry.bytes;
            }
            self.0.push_back(Entry {
                path: file.to_owned(),
                digest,
                bytes,
                last_used: now,
                slot: Arc::clone(&slot),
            });
        }
        slot
    }
}

/// Read the same bounded text we hash and parse. A timestamp can survive
/// an edit or a checkout switch. Parsing runs outside the cache lock.
fn load(file: &Path) -> Option<Parsed> {
    static CACHE: OnceLock<Mutex<ParseCache>> = OnceLock::new();
    let metadata = std::fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    let digest = Sha256::digest(text.as_bytes()).into();
    let slot = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .map(|mut cache| cache.slot(file, digest, text.len(), Instant::now()))
        .unwrap_or_default();
    slot.get_or_init(|| {
        let entries = match file.extension().and_then(|ext| ext.to_str()) {
            Some("toml") => parse_codex(&text)?,
            _ => parse_json(&text)?,
        };
        Some(Arc::new(entries))
    })
    .clone()
}

fn string_field(table: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    table.get(key)?.as_str().map(str::to_owned)
}

fn json_entries(
    servers: &serde_json::Value,
    scope: &str,
    out: &mut Vec<ServerEntry>,
) -> Option<()> {
    for (name, server) in servers.as_object()? {
        let Some(table) = server.as_object() else {
            continue;
        };
        out.push(ServerEntry {
            name: name.clone(),
            scope: scope.to_string(),
            cwd: string_field(table, "cwd"),
            command: string_field(table, "command"),
            args: table
                .get("args")
                .and_then(serde_json::Value::as_array)
                .map(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    Some(())
}

fn parse_json(text: &str) -> Option<Vec<ServerEntry>> {
    let root: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut out = Vec::new();
    if let Some(servers) = root.get("mcpServers") {
        json_entries(servers, "user", &mut out);
    }
    if let Some(projects) = root.get("projects").and_then(serde_json::Value::as_object) {
        for (path, project) in projects {
            if let Some(servers) = project.get("mcpServers") {
                json_entries(servers, &format!("project:{path}"), &mut out);
            }
        }
    }
    Some(out)
}

fn parse_codex(text: &str) -> Option<Vec<ServerEntry>> {
    let root: toml::Value = toml::from_str(text).ok()?;
    let mut out = Vec::new();
    for (name, server) in root.get("mcp_servers")?.as_table()? {
        let Some(table) = server.as_table() else {
            continue;
        };
        let text = |key: &str| table.get(key)?.as_str().map(str::to_owned);
        out.push(ServerEntry {
            name: name.clone(),
            scope: "user".into(),
            cwd: text("cwd"),
            command: text("command"),
            args: table
                .get("args")
                .and_then(toml::Value::as_array)
                .map(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    Some(out)
}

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
