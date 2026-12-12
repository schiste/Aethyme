//! `aethyme mcp repair --front-door`: render the agent configuration entries
//! that point an agent at the front door ([`super::front_door`]).
//!
//! What it writes, per agent (Codex `config.toml`, Claude `~/.claude.json`):
//! - for each `--server NAME`, the agent's entry `NAME` becomes a URL entry
//!   for `http://127.0.0.1:<port>/mcp/NAME` with the bearer token: Codex
//!   `url` plus `bearer_token_env_var = "AETHYME_MCP_TOKEN"` (or, with
//!   `--literal-token`, `http_headers`), Claude `{"type": "http", "url",
//!   "headers"}` (`${AETHYME_MCP_TOKEN}` expansion, or the literal token);
//! - with `--repo-entry`, the entry it replaces is kept under `NAME-repo`
//!   exactly as it was (a stdio server started per agent, in the agent's own
//!   checkout), for the tools that act on the checkout and must not run in a
//!   shared server;
//! - with `--replace-plugin-playwright`, a user entry `playwright` behind the
//!   front door, and the plugin-provided Playwright disabled (Codex
//!   `[plugins."playwright@claude-plugins-official"] enabled = false`,
//!   Claude `enabledPlugins` in `~/.claude/settings.json`).
//!
//! Safety is [`super::repair`]'s: a file that does not parse is reported and
//! never written; formatting and key order are kept (TOML through a
//! format-preserving editor, JSON by replacing byte ranges); the original goes
//! to a 0600 backup under `<host state>/mcp/repair-backups/` before any write;
//! the write is compare-and-swap with retries. Nothing is silent: `--check`
//! (the default) prints the exact diff of each file and writes nothing. The
//! diff masks every value under `env`, `headers`, `http_headers` and
//! `env_http_headers`, and the value of a flag whose name suggests a secret,
//! so a credential in an existing entry never reaches the terminal.
//!
//! An existing entry that is already a URL entry for another address is never
//! replaced (`existing_remote_entry`); a Claude project-scoped entry of the
//! same name shadows the user-scoped one and is reported, not edited.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;
use serde_json::{Value, json};
use similar::TextDiff;

use super::front_door::{DEFAULT_PORT, TOKEN_ENV, TokenStore};
use super::json_span::{self, Edit, Kind, Node};
use super::repair::{self, Locations, Target, TargetKind};
use super::telemetry::{self, Event};

/// The Claude plugin (and Codex plugin table) key of the marketplace Playwright.
pub const PLAYWRIGHT_PLUGIN: &str = "playwright@claude-plugins-official";
/// The user entry that replaces it.
pub const PLAYWRIGHT_ENTRY: &str = "playwright";
pub const SCHEMA: &str = "aethyme.mcp-front-door-wiring/v1";

/// What to render.
#[derive(Debug, Clone)]
pub struct Wiring {
    /// Agent entry names to move behind the front door.
    pub servers: Vec<String>,
    pub repo_entry: bool,
    pub replace_plugin_playwright: bool,
    pub port: u16,
    /// The token to write literally (`--literal-token`), else the entries
    /// read `$AETHYME_MCP_TOKEN`.
    pub literal_token: Option<String>,
}

impl Wiring {
    fn url(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/mcp/{name}", self.port)
    }

    /// Every entry name to wire, with whether its replaced entry is kept.
    fn entries(&self) -> Vec<(String, bool)> {
        let mut entries: Vec<(String, bool)> = self
            .servers
            .iter()
            .map(|name| (name.clone(), self.repo_entry))
            .collect();
        if self.replace_plugin_playwright
            && !entries.iter().any(|(name, _)| name == PLAYWRIGHT_ENTRY)
        {
            entries.push((PLAYWRIGHT_ENTRY.to_string(), false));
        }
        entries
    }

    fn bearer_value(&self, claude: bool) -> String {
        match (&self.literal_token, claude) {
            (Some(token), _) => format!("Bearer {token}"),
            (None, true) => format!("Bearer ${{{TOKEN_ENV}}}"),
            (None, false) => String::new(),
        }
    }
}

/// One edit, named without any value from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub entry: String,
    /// `set_front_door_url`, `keep_stdio_entry`, `add_front_door_url`,
    /// `disable_plugin`.
    pub action: &'static str,
    /// `would_change`, `changed`, `unchanged`, `refused`, `note`.
    pub state: &'static str,
    pub reason: Option<&'static str>,
}

fn change(
    entry: &str,
    action: &'static str,
    state: &'static str,
    reason: Option<&'static str>,
) -> Change {
    Change {
        entry: entry.to_string(),
        action,
        state,
        reason,
    }
}

/// What happened to one file.
#[derive(Debug, Clone, Serialize)]
pub struct FileResult {
    pub agent: &'static str,
    pub file: PathBuf,
    /// `absent`, `scanned`, `repaired`, `parse_error`, `unreadable`,
    /// `refused_symlink`, `refused_loose_permissions`, `contended`,
    /// `write_failed`.
    pub state: &'static str,
    pub detail: Option<String>,
    pub changes: Vec<Change>,
    pub backup: Option<PathBuf>,
    /// The unified diff, secrets masked (empty when nothing would change).
    pub diff: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub mode: &'static str,
    pub port: u16,
    pub token_delivery: &'static str,
    pub token_file: Option<PathBuf>,
    pub files: Vec<FileResult>,
    pub changed: usize,
}

// ---------------------------------------------------------------------------
// Rendering

/// Which file a renderer edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Codex,
    ClaudeUser,
    ClaudeSettings,
}

impl FileKind {
    fn agent(self) -> &'static str {
        match self {
            FileKind::Codex => "codex",
            FileKind::ClaudeUser | FileKind::ClaudeSettings => "claude",
        }
    }
}

/// The new text of a file and what changed. `Err` names a problem without
/// quoting the file.
pub fn render(
    kind: FileKind,
    text: &str,
    wiring: &Wiring,
) -> Result<(String, Vec<Change>), String> {
    match kind {
        FileKind::Codex => render_codex(text, wiring),
        FileKind::ClaudeUser => render_claude_user(text, wiring),
        FileKind::ClaudeSettings => render_claude_settings(text, wiring),
    }
}

const LAUNCH_KEYS: [&str; 5] = ["command", "args", "env", "env_vars", "cwd"];

fn toml_error(text: &str, error: &toml_edit::TomlError) -> String {
    match error.span() {
        Some(span) => format!(
            "TOML syntax error on line {}",
            text[..span.start.min(text.len())].matches('\n').count() + 1
        ),
        None => "TOML syntax error".to_string(),
    }
}

fn render_codex(text: &str, wiring: &Wiring) -> Result<(String, Vec<Change>), String> {
    let mut document: toml_edit::DocumentMut =
        text.parse().map_err(|error| toml_error(text, &error))?;
    let mut changes = Vec::new();
    if document.get("mcp_servers").is_none() && !wiring.entries().is_empty() {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        document.insert("mcp_servers", toml_edit::Item::Table(table));
    }
    for (name, keep) in wiring.entries() {
        let url = wiring.url(&name);
        let servers = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or("mcp_servers is not a table")?;
        let existing = servers.get(&name).cloned();
        let Some(existing) = existing else {
            let mut table = toml_edit::Table::new();
            fill_codex_url(&mut table, &url, wiring);
            servers.insert(&name, toml_edit::Item::Table(table));
            changes.push(change(&name, "add_front_door_url", "would_change", None));
            continue;
        };
        let Some(table) = existing.as_table_like() else {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_not_a_table"),
            ));
            continue;
        };
        let current_url = table.get("url").and_then(toml_edit::Item::as_str);
        if let Some(current) = current_url {
            if current == url {
                changes.push(change(&name, "set_front_door_url", "unchanged", None));
            } else {
                changes.push(change(
                    &name,
                    "set_front_door_url",
                    "refused",
                    Some("existing_remote_entry"),
                ));
            }
            continue;
        }
        if table.get("command").is_none() {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_has_no_command"),
            ));
            continue;
        }
        let repo_name = format!("{name}-repo");
        if keep {
            if servers.contains_key(&repo_name) {
                changes.push(change(
                    &repo_name,
                    "keep_stdio_entry",
                    "unchanged",
                    Some("already_present"),
                ));
            } else {
                let mut kept = existing.clone();
                if let Some(kept_table) = kept.as_table_mut() {
                    // After every table of the file, in the order it had.
                    reposition(kept_table, &mut KEPT_POSITION_BASE.clone());
                }
                servers.insert(&repo_name, kept);
                changes.push(change(&repo_name, "keep_stdio_entry", "would_change", None));
            }
        }
        let entry = servers
            .get_mut(&name)
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or("an entry disappeared")?;
        for key in LAUNCH_KEYS {
            entry.remove(key);
        }
        fill_codex_url_like(entry, &url, wiring);
        changes.push(change(&name, "set_front_door_url", "would_change", None));
    }
    if wiring.replace_plugin_playwright {
        let plugins = document
            .entry("plugins")
            .or_insert_with(|| {
                let mut table = toml_edit::Table::new();
                table.set_implicit(true);
                toml_edit::Item::Table(table)
            })
            .as_table_like_mut()
            .ok_or("plugins is not a table")?;
        let plugin = plugins
            .entry(PLAYWRIGHT_PLUGIN)
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or("the Playwright plugin entry is not a table")?;
        let already_off = plugin.get("enabled").and_then(toml_edit::Item::as_bool) == Some(false);
        if already_off {
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "unchanged",
                None,
            ));
        } else {
            plugin.insert("enabled", toml_edit::value(false));
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "would_change",
                None,
            ));
        }
    }
    Ok((document.to_string(), changes))
}

/// Where a kept entry's tables sort: after everything the file has.
const KEPT_POSITION_BASE: usize = 1_000_000;

fn reposition(table: &mut toml_edit::Table, next: &mut usize) {
    table.set_position(*next);
    *next += 1;
    for (_, item) in table.iter_mut() {
        if let Some(child) = item.as_table_mut() {
            reposition(child, next);
        }
    }
}

fn fill_codex_url(table: &mut toml_edit::Table, url: &str, wiring: &Wiring) {
    fill_codex_url_like(table, url, wiring);
}

fn fill_codex_url_like(table: &mut dyn toml_edit::TableLike, url: &str, wiring: &Wiring) {
    table.insert("url", toml_edit::value(url));
    match &wiring.literal_token {
        Some(token) => {
            let mut headers = toml_edit::InlineTable::new();
            headers.insert("Authorization", format!("Bearer {token}").into());
            table.insert("http_headers", toml_edit::value(headers));
        }
        None => {
            table.insert("bearer_token_env_var", toml_edit::value(TOKEN_ENV));
        }
    }
}

// --- JSON ------------------------------------------------------------------

fn parse_json(text: &str) -> Result<Node, String> {
    let root = json_span::parse(text)?;
    if matches!(root.kind, Kind::Object(_)) {
        Ok(root)
    } else {
        Err("the top level is not an object".into())
    }
}

fn is_multiline(text: &str, node: &Node) -> bool {
    text[node.start..node.end].contains('\n')
}

fn pretty(value: &Value, multiline: bool, indent: &str) -> String {
    if !multiline {
        return value.to_string();
    }
    serde_json::to_string_pretty(value)
        .unwrap_or_default()
        .replace('\n', &format!("\n{indent}"))
}

/// Edits that add `members` (key, value) to the object `object`.
fn append_members(text: &str, object: &Node, members: &[(String, Value)]) -> Vec<Edit> {
    if members.is_empty() {
        return Vec::new();
    }
    let multiline = is_multiline(text, object);
    let unit = json_span::indent_unit(text);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let existing = object.members();
    let (child_indent, closing_indent) = match existing.last() {
        Some(last) => (
            json_span::line_indent(text, last.key_start).to_string(),
            json_span::line_indent(text, object.start).to_string(),
        ),
        None => {
            let closing = json_span::line_indent(text, object.start).to_string();
            (format!("{closing}{unit}"), closing)
        }
    };
    let rendered: Vec<String> = members
        .iter()
        .map(|(key, value)| {
            format!(
                "{}: {}",
                json_span::quote(key),
                pretty(value, multiline, &child_indent)
            )
        })
        .collect();
    match existing.last() {
        Some(last) => {
            let joiner = if multiline {
                format!(",{newline}{child_indent}")
            } else {
                ", ".to_string()
            };
            vec![Edit {
                start: last.value.end,
                end: last.value.end,
                text: format!("{joiner}{}", rendered.join(&joiner)),
            }]
        }
        None => {
            let body = if multiline {
                format!(
                    "{{{newline}{child_indent}{}{newline}{closing_indent}}}",
                    rendered.join(&format!(",{newline}{child_indent}"))
                )
            } else {
                format!("{{{}}}", rendered.join(", "))
            };
            vec![Edit {
                start: object.start,
                end: object.end,
                text: body,
            }]
        }
    }
}

fn claude_entry(wiring: &Wiring, name: &str) -> Value {
    json!({
        "type": "http",
        "url": wiring.url(name),
        "headers": {"Authorization": wiring.bearer_value(true)},
    })
}

fn render_claude_user(text: &str, wiring: &Wiring) -> Result<(String, Vec<Change>), String> {
    let root = parse_json(text)?;
    let mut changes = Vec::new();
    let mut edits = Vec::new();
    let mut new_members: Vec<(String, Value)> = Vec::new();
    let servers = root.get("mcpServers").map(|member| &member.value);
    if let Some(node) = servers
        && !matches!(node.kind, Kind::Object(_))
    {
        return Err("mcpServers is not an object".into());
    }
    for (name, keep) in wiring.entries() {
        let url = wiring.url(&name);
        let existing = servers
            .and_then(|map| map.get(&name))
            .map(|member| &member.value);
        if !projects_with(&root, &name).is_empty() {
            changes.push(change(
                &name,
                "set_front_door_url",
                "note",
                Some("project_entry_shadows_user_entry"),
            ));
        }
        let Some(existing) = existing else {
            new_members.push((name.clone(), claude_entry(wiring, &name)));
            changes.push(change(&name, "add_front_door_url", "would_change", None));
            continue;
        };
        if !matches!(existing.kind, Kind::Object(_)) {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_not_an_object"),
            ));
            continue;
        }
        if let Some(current) = existing.get("url").and_then(|member| member.value.as_str()) {
            if current == url {
                changes.push(change(&name, "set_front_door_url", "unchanged", None));
            } else {
                changes.push(change(
                    &name,
                    "set_front_door_url",
                    "refused",
                    Some("existing_remote_entry"),
                ));
            }
            continue;
        }
        if existing.get("command").is_none() {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_has_no_command"),
            ));
            continue;
        }
        let repo_name = format!("{name}-repo");
        if keep {
            if servers.is_some_and(|map| map.get(&repo_name).is_some()) {
                changes.push(change(
                    &repo_name,
                    "keep_stdio_entry",
                    "unchanged",
                    Some("already_present"),
                ));
            } else {
                let kept: Value = serde_json::from_str(&text[existing.start..existing.end])
                    .map_err(|_| "an entry is not valid JSON".to_string())?;
                new_members.push((repo_name.clone(), kept));
                changes.push(change(&repo_name, "keep_stdio_entry", "would_change", None));
            }
        }
        let multiline = is_multiline(text, existing);
        let indent = json_span::line_indent(text, existing.start);
        edits.push(Edit {
            start: existing.start,
            end: existing.end,
            text: pretty(&claude_entry(wiring, &name), multiline, indent),
        });
        changes.push(change(&name, "set_front_door_url", "would_change", None));
    }
    match servers {
        Some(map) => edits.extend(append_members(text, map, &new_members)),
        None if !new_members.is_empty() => {
            edits.extend(append_members(
                text,
                &root,
                &[(
                    "mcpServers".to_string(),
                    Value::Object(new_members.into_iter().collect()),
                )],
            ));
        }
        None => {}
    }
    Ok((json_span::apply(text, edits)?, changes))
}

/// Claude project scopes that define an entry called `name`.
fn projects_with<'a>(root: &'a Node, name: &str) -> Vec<(&'a str, &'a Node)> {
    let Some(projects) = root.get("projects") else {
        return Vec::new();
    };
    projects
        .value
        .members()
        .iter()
        .filter_map(|project| {
            let entry = project.value.get("mcpServers")?.value.get(name)?;
            Some((project.key.as_str(), &entry.value))
        })
        .collect()
}

fn render_claude_settings(text: &str, wiring: &Wiring) -> Result<(String, Vec<Change>), String> {
    if !wiring.replace_plugin_playwright {
        return Ok((text.to_string(), Vec::new()));
    }
    let root = parse_json(text)?;
    let enabled = root.get("enabledPlugins").map(|member| &member.value);
    let mut changes = Vec::new();
    let edits = match enabled {
        Some(object) if matches!(object.kind, Kind::Object(_)) => {
            match object.get(PLAYWRIGHT_PLUGIN) {
                Some(member) => {
                    if text[member.value.start..member.value.end].trim() == "false" {
                        changes.push(change(
                            PLAYWRIGHT_PLUGIN,
                            "disable_plugin",
                            "unchanged",
                            None,
                        ));
                        Vec::new()
                    } else {
                        changes.push(change(
                            PLAYWRIGHT_PLUGIN,
                            "disable_plugin",
                            "would_change",
                            None,
                        ));
                        vec![Edit {
                            start: member.value.start,
                            end: member.value.end,
                            text: "false".into(),
                        }]
                    }
                }
                None => {
                    changes.push(change(
                        PLAYWRIGHT_PLUGIN,
                        "disable_plugin",
                        "would_change",
                        None,
                    ));
                    append_members(
                        text,
                        object,
                        &[(PLAYWRIGHT_PLUGIN.to_string(), Value::Bool(false))],
                    )
                }
            }
        }
        Some(_) => return Err("enabledPlugins is not an object".into()),
        None => {
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "would_change",
                None,
            ));
            append_members(
                text,
                &root,
                &[(
                    "enabledPlugins".to_string(),
                    json!({PLAYWRIGHT_PLUGIN: false}),
                )],
            )
        }
    };
    Ok((json_span::apply(text, edits)?, changes))
}

// ---------------------------------------------------------------------------
// Masking, for the diff only

const SECRET_WORDS: [&str; 6] = ["token", "key", "secret", "password", "auth", "credential"];

fn secretive(flag: &str) -> bool {
    let lower = flag.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
}

/// `--name` made of letters, digits and dashes, starting with a letter.
fn long_flag_name(name: &str) -> bool {
    name.strip_prefix("--").is_some_and(|rest| {
        rest.chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Exactly a flag name: `--name` or `-` plus one letter.
fn strict_flag(text: &str) -> bool {
    long_flag_name(text)
        || text
            .strip_prefix('-')
            .is_some_and(|rest| rest.len() == 1 && rest.chars().all(|c| c.is_ascii_alphabetic()))
}

/// A command-line argument for the diff. Credentials hide in values in too
/// many shapes (`--header X`, `-e NAME=v`, `-pSECRET`, `sh -c "<script>"`, a
/// bare positional) to find them, so every value is hidden and only flag
/// names remain: a strict flag name stays, `--name=value` becomes
/// `--name=***` (only for a plain name), an attached short option `-Xvalue`
/// becomes `-X***`, and everything else is `***`.
fn mask_arg(text: &str) -> String {
    if strict_flag(text) {
        return text.to_string();
    }
    if let Some((name, _)) = text.split_once('=')
        && long_flag_name(name)
    {
        return format!("{name}=***");
    }
    let mut chars = text.chars();
    if chars.next() == Some('-')
        && let Some(letter) = chars.next().filter(char::is_ascii_alphabetic)
        && text.len() > 2
    {
        return format!("-{letter}***");
    }
    "***".to_string()
}

/// `mask_arg` over a whole argument list. The element after a secret-like
/// flag is always `***`, whatever it looks like.
fn mask_arg_list(items: &[String]) -> Vec<String> {
    let mut after_secret = false;
    items
        .iter()
        .map(|text| {
            if after_secret {
                after_secret = false;
                return "***".to_string();
            }
            after_secret = strict_flag(text) && secretive(text);
            mask_arg(text)
        })
        .collect()
}

fn hide_json(value: &mut Value) {
    match value {
        Value::String(text) => *text = "***".into(),
        Value::Array(items) => items.iter_mut().for_each(hide_json),
        Value::Object(map) => map.values_mut().for_each(hide_json),
        _ => {}
    }
}

fn mask_args(args: &mut [Value]) {
    let texts: Vec<String> = args
        .iter()
        .map(|argument| argument.as_str().unwrap_or_default().to_string())
        .collect();
    let masked = mask_arg_list(&texts);
    for (argument, text) in args.iter_mut().zip(masked) {
        if argument.is_string() {
            *argument = Value::String(text);
        } else {
            hide_json(argument);
        }
    }
}

/// A URL without its user information, query or fragment.
fn mask_url(text: &str) -> String {
    let Some((scheme, rest)) = text.split_once("://") else {
        return text.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let userinfo = if host.len() == authority.len() {
        ""
    } else {
        "***@"
    };
    let (path, trailer) = match tail.find(['?', '#']) {
        Some(index) => (&tail[..index], "?***"),
        None => (tail, ""),
    };
    format!("{scheme}://{userinfo}{host}{path}{trailer}")
}

#[cfg(test)]
pub fn mask_arg_for_tests(items: &[&str]) -> Vec<String> {
    let owned: Vec<String> = items.iter().map(ToString::to_string).collect();
    mask_arg_list(&owned)
}

#[cfg(test)]
pub fn masked_for_tests(kind: FileKind, text: &str) -> String {
    masked(kind, text)
}

#[cfg(test)]
pub fn mask_url_for_tests(text: &str) -> String {
    mask_url(text)
}

/// Any string value outside `args`: a bearer credential is hidden whole, a
/// URL loses its credentials.
fn mask_text(text: &str) -> String {
    if text.to_ascii_lowercase().contains("bearer ") {
        "***".to_string()
    } else if text.contains("://") {
        mask_url(text)
    } else {
        text.to_string()
    }
}

const MASK_ALL_VALUES: [&str; 4] = ["env", "headers", "http_headers", "env_http_headers"];

fn mask_json_value(key: &str, value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mask_all = MASK_ALL_VALUES.contains(&key);
            for (child_key, child) in map.iter_mut() {
                if mask_all && child.is_string() {
                    *child = Value::String("***".into());
                } else {
                    mask_json_value(child_key, child);
                }
            }
        }
        Value::Array(items) if key == "args" => mask_args(items),
        Value::Array(items) => {
            for item in items {
                mask_json_value(key, item);
            }
        }
        Value::String(text) => *text = mask_text(text),
        _ => {}
    }
}

fn hide_toml(value: &mut toml_edit::Value) {
    match value {
        toml_edit::Value::String(_) => *value = toml_edit::Value::from("***"),
        toml_edit::Value::Array(array) => array.iter_mut().for_each(hide_toml),
        toml_edit::Value::InlineTable(table) => {
            for (_, child) in table.iter_mut() {
                hide_toml(child);
            }
        }
        _ => {}
    }
}

fn mask_toml_value(value: &mut toml_edit::Value, key: &str) {
    match value {
        toml_edit::Value::String(text) => {
            let masked = mask_text(text.value());
            if masked != *text.value() {
                *value = toml_edit::Value::from(masked);
            }
        }
        toml_edit::Value::Array(array) if key == "args" => {
            let texts: Vec<String> = array
                .iter()
                .map(|slot| slot.as_str().unwrap_or_default().to_string())
                .collect();
            let masked = mask_arg_list(&texts);
            for (slot, text) in array.iter_mut().zip(masked) {
                if slot.is_str() {
                    *slot = toml_edit::Value::from(text);
                } else {
                    hide_toml(slot);
                }
            }
        }
        toml_edit::Value::Array(array) => {
            for slot in array.iter_mut() {
                mask_toml_value(slot, key);
            }
        }
        toml_edit::Value::InlineTable(table) => {
            let mask_all = MASK_ALL_VALUES.contains(&key);
            for (name, child) in table.iter_mut() {
                if mask_all && child.is_str() {
                    *child = toml_edit::Value::from("***");
                } else {
                    mask_toml_value(child, name.get());
                }
            }
        }
        _ => {}
    }
}

fn mask_toml_table(table: &mut dyn toml_edit::TableLike, key: &str) {
    let mask_all = MASK_ALL_VALUES.contains(&key);
    let keys: Vec<String> = table.iter().map(|(name, _)| name.to_string()).collect();
    for name in keys {
        let Some(child) = table.get_mut(&name) else {
            continue;
        };
        if mask_all && child.as_value().is_some_and(toml_edit::Value::is_str) {
            *child = toml_edit::value("***");
        } else {
            mask_toml(child, &name);
        }
    }
}

fn mask_toml(item: &mut toml_edit::Item, key: &str) {
    if let Some(table) = item.as_table_like_mut() {
        mask_toml_table(table, key);
    } else if let Some(tables) = item.as_array_of_tables_mut() {
        for table in tables.iter_mut() {
            mask_toml_table(table, key);
        }
    } else if let Some(value) = item.as_value_mut() {
        mask_toml_value(value, key);
    }
}

/// The text with credentials masked, formatting kept as far as the parser
/// allows; text that does not parse is replaced by a note.
fn masked(kind: FileKind, text: &str) -> String {
    match kind {
        FileKind::Codex => match text.parse::<toml_edit::DocumentMut>() {
            Ok(mut document) => {
                mask_toml(document.as_item_mut(), "");
                document.to_string()
            }
            Err(_) => "(unparsable)\n".into(),
        },
        FileKind::ClaudeUser | FileKind::ClaudeSettings => {
            match serde_json::from_str::<Value>(text) {
                Ok(mut value) => {
                    mask_json_value("", &mut value);
                    serde_json::to_string_pretty(&value).unwrap_or_default() + "\n"
                }
                Err(_) => "(unparsable)\n".into(),
            }
        }
    }
}

/// A unified diff of the two texts with credentials masked. JSON files are
/// compared in a normalised rendering, so the diff shows content, not the
/// file's own spacing.
pub fn masked_diff(kind: FileKind, before: &str, after: &str, label: &str) -> String {
    let (old, new) = (masked(kind, before), masked(kind, after));
    if old == new {
        return String::new();
    }
    TextDiff::from_lines(&old, &new)
        .unified_diff()
        .context_radius(2)
        .header(&format!("{label} (before)"), &format!("{label} (after)"))
        .to_string()
}

// ---------------------------------------------------------------------------
// Running

/// Where each file is.
#[derive(Debug, Clone)]
pub struct Files {
    pub locations: Locations,
    pub claude_settings: Option<PathBuf>,
}

fn targets(files: &Files, agent: Option<&str>) -> Vec<(FileKind, Target)> {
    let wants = |name: &str| agent.is_none_or(|agent| agent == name);
    let mut out = Vec::new();
    let target = |kind: TargetKind, path: &PathBuf| Target {
        kind,
        path: path.clone(),
        writable: true,
        not_writable_reason: None,
    };
    if wants("codex")
        && let Some(path) = &files.locations.codex
    {
        out.push((FileKind::Codex, target(TargetKind::CodexToml, path)));
    }
    if wants("claude") {
        if let Some(path) = &files.locations.claude {
            out.push((FileKind::ClaudeUser, target(TargetKind::ClaudeUser, path)));
        }
        if let Some(path) = &files.claude_settings {
            out.push((
                FileKind::ClaudeSettings,
                target(TargetKind::ClaudeUser, path),
            ));
        }
    }
    out
}

/// Plan, and with `apply` write, every file.
pub fn run(
    wiring: &Wiring,
    files: &Files,
    agent: Option<&str>,
    apply: bool,
    backup_dir: &Path,
) -> Report {
    let _span = crate::phase_telemetry::span("mcp_front_door_wiring");
    let mut results = Vec::new();
    for (kind, target) in targets(files, agent) {
        results.push(process(
            kind,
            &target,
            wiring,
            apply,
            backup_dir,
            &files.locations,
        ));
    }
    let changed = results
        .iter()
        .flat_map(|file| &file.changes)
        .filter(|change| matches!(change.state, "would_change" | "changed"))
        .count();
    Report {
        schema: SCHEMA,
        mode: if apply { "apply" } else { "check" },
        port: wiring.port,
        token_delivery: if wiring.literal_token.is_some() {
            "literal"
        } else {
            "env"
        },
        token_file: None,
        files: results,
        changed,
    }
}

fn empty(
    kind: FileKind,
    target: &Target,
    state: &'static str,
    detail: Option<String>,
) -> FileResult {
    FileResult {
        agent: kind.agent(),
        file: target.path.clone(),
        state,
        detail,
        changes: Vec::new(),
        backup: None,
        diff: String::new(),
    }
}

fn process(
    kind: FileKind,
    target: &Target,
    wiring: &Wiring,
    apply: bool,
    backup_dir: &Path,
    locations: &Locations,
) -> FileResult {
    let real = match repair::real_path(&target.path, locations.home.as_deref()) {
        Ok(real) => real,
        Err(state) => return empty(kind, target, state, None),
    };
    if apply {
        repair::sweep_temporaries(&real);
    }
    let mut result = empty(kind, target, "scanned", None);
    let mut backup: Option<PathBuf> = None;
    for attempt in 1..=repair::ATTEMPTS {
        if attempt > 1 {
            repair::backoff(attempt);
        }
        let (bytes, before, mode) = match repair::fingerprint(&real) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                result.state = "absent";
                return result;
            }
            Err(_) => {
                result.state = "unreadable";
                return result;
            }
        };
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            result.state = "parse_error";
            result.detail = Some("not UTF-8".into());
            return result;
        };
        let (new_text, changes) = match render(kind, &text, wiring) {
            Ok(rendered) => rendered,
            Err(detail) => {
                result.state = "parse_error";
                result.detail = Some(detail);
                return result;
            }
        };
        result.diff = masked_diff(kind, &text, &new_text, &target.path.display().to_string());
        result.changes = changes;
        // A literal token in a file others can read is a leaked token: refuse
        // (check and apply alike), whether this run writes it or the entry
        // already holds it.
        if let Some(token) = &wiring.literal_token
            && kind != FileKind::ClaudeSettings
            && new_text.contains(token.as_str())
            && mode & 0o077 != 0
        {
            result.state = "refused_loose_permissions";
            result.detail = Some(format!(
                "the file is mode {mode:04o} and would hold the front-door token: run \
                 `chmod 600` on it (or use the env-var form without --literal-token); \
                 nothing was written"
            ));
            return result;
        }
        let writes = new_text != text;
        if !apply || !writes {
            return result;
        }
        // The result must still parse, and every entry we meant to wire must
        // now be there.
        if render(kind, &new_text, wiring).is_err() {
            result.state = "write_failed";
            result.detail = Some("the rewritten file did not verify; nothing written".into());
            return result;
        }
        if backup.is_none() {
            match repair::write_backup(backup_dir, target, &bytes) {
                Ok(path) => backup = Some(path),
                Err(error) => {
                    result.state = "write_failed";
                    result.detail = Some(format!("cannot write the backup: {error}"));
                    return result;
                }
            }
        }
        result.backup.clone_from(&backup);
        match repair::swap(&real, new_text.as_bytes(), mode, &before, &mut || {}) {
            Ok(true) => {
                result.state = "repaired";
                for change in &mut result.changes {
                    if change.state == "would_change" {
                        change.state = "changed";
                    }
                }
                return result;
            }
            Ok(false) => {}
            Err(error) => {
                result.state = "write_failed";
                result.detail = Some(error.to_string());
                return result;
            }
        }
    }
    result.state = "contended";
    result
}

/// Record a run in `events.jsonl` (counts only).
pub fn record(host: &Path, report: &Report, command_ms: u64) {
    let failed = report.files.iter().any(|file| {
        matches!(
            file.state,
            "contended" | "write_failed" | "parse_error" | "refused_loose_permissions"
        )
    });
    let event = Event {
        at_ms: telemetry::now_ms(),
        command: "repair-front-door".into(),
        name: "-".into(),
        outcome: if failed { "error" } else { report.mode }.into(),
        reason: None,
        copy: None,
        key: None,
        phases_ms: BTreeMap::from([("total".to_string(), command_ms)]),
        shadowed: false,
        fallback: false,
        warnings: Vec::new(),
    };
    crate::warn_unrecorded(
        "record a front-door wiring run",
        telemetry::append(host, &event),
    );
}

// ---------------------------------------------------------------------------
// Command line

pub const USAGE: &str = "\
  aethyme mcp repair --front-door [--check|--apply] [--server <entry>]...
                     [--repo-entry] [--replace-plugin-playwright]
                     [--literal-token] [--port <n>] [--agent codex|claude]
                     [--codex-config <path>] [--claude-config <path>]
                     [--claude-settings <path>] [--json]
      Point agent entries at the front door (`aethyme mcp front-door`): each
      --server <entry> (opt in one at a time, for example mordor_staging)
      becomes a URL entry with the host bearer token. --repo-entry keeps the
      entry it replaces as <entry>-repo, a stdio server per agent for tools
      that act on the agent's checkout. --replace-plugin-playwright adds the
      user entry `playwright` and disables the marketplace plugin's.
      --check (the default) prints the exact diff of every file, with
      credentials masked, and writes nothing; --apply backs each file up
      (0600, <host state>/mcp/repair-backups/) and writes only what the diff
      shows. Without --literal-token the entries read $AETHYME_MCP_TOKEN
      (export it where the agent starts); with it the token is written into
      the agent's file.
";

/// `aethyme mcp repair --front-door ...`.
pub fn run_command(args: &[String]) -> u8 {
    let started = Instant::now();
    let json = args.iter().any(|arg| arg == "--json");
    let fail = |code: &str, message: &str, exit: u8| {
        if json {
            println!(
                "{}",
                json!({"schema": super::cli::ERROR_SCHEMA, "code": code, "message": message})
            );
        } else {
            eprintln!("aethyme mcp repair: {message}");
        }
        exit
    };
    let usage = crate::exit_status::USAGE;
    let mut servers: Vec<String> = Vec::new();
    let (mut apply, mut check, mut repo_entry, mut replace, mut literal) =
        (false, false, false, false, false);
    let mut port = DEFAULT_PORT;
    let (mut agent, mut codex, mut claude, mut settings): (
        Option<String>,
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
    ) = (None, None, None, None);
    let mut iterator = args.iter();
    while let Some(arg) = iterator.next() {
        let mut value = |name: &str| {
            iterator
                .next()
                .cloned()
                .ok_or(format!("{name} takes a value"))
        };
        let parsed: Result<(), String> = match arg.as_str() {
            "--front-door" | "--json" => Ok(()),
            "--apply" => {
                apply = true;
                Ok(())
            }
            "--check" => {
                check = true;
                Ok(())
            }
            "--repo-entry" => {
                repo_entry = true;
                Ok(())
            }
            "--replace-plugin-playwright" => {
                replace = true;
                Ok(())
            }
            "--literal-token" => {
                literal = true;
                Ok(())
            }
            "--server" => value("--server").map(|name| servers.push(name)),
            "--agent" => value("--agent").map(|name| agent = Some(name)),
            "--codex-config" => {
                value("--codex-config").map(|path| codex = Some(PathBuf::from(path)))
            }
            "--claude-config" => {
                value("--claude-config").map(|path| claude = Some(PathBuf::from(path)))
            }
            "--claude-settings" => {
                value("--claude-settings").map(|path| settings = Some(PathBuf::from(path)))
            }
            "--port" => value("--port").and_then(|text| {
                text.parse::<u16>()
                    .ok()
                    .filter(|port| *port != 0)
                    .map(|number| port = number)
                    .ok_or_else(|| "--port takes a number from 1 to 65535".to_string())
            }),
            other => Err(format!("unexpected argument {other:?}")),
        };
        if let Err(message) = parsed {
            return fail("usage", &message, usage);
        }
    }
    if apply && check {
        return fail("usage", "use --check or --apply, not both", usage);
    }
    if agent
        .as_deref()
        .is_some_and(|agent| agent != "codex" && agent != "claude")
    {
        return fail("usage", "--agent takes codex or claude", usage);
    }
    if servers.is_empty() && !replace {
        return fail(
            "usage",
            "name at least one --server <entry> (opt in one server at a time) or --replace-plugin-playwright",
            usage,
        );
    }
    if servers.iter().any(|name| !valid_entry_name(name)) {
        return fail(
            "usage",
            "an entry name may use letters, digits, '-', '_' and '.' only",
            usage,
        );
    }
    let Some(host) = super::host_directory() else {
        return fail(
            "no_host_state",
            "the host state directory cannot be resolved",
            crate::exit_status::ENVIRONMENT,
        );
    };
    let store = TokenStore::new(&host);
    let literal_token = if literal {
        // A check shows the shape with a placeholder; only --apply creates
        // or reads the real token.
        if apply {
            match store.load_or_create() {
                Ok(token) => Some(token),
                Err(error) => {
                    return fail(
                        "token_unusable",
                        &format!("the front-door token is unusable: {error}"),
                        crate::exit_status::REFUSED,
                    );
                }
            }
        } else {
            Some("<token>".to_string())
        }
    } else {
        None
    };
    let wiring = Wiring {
        servers,
        repo_entry,
        replace_plugin_playwright: replace,
        port,
        literal_token,
    };
    let cwd = std::env::current_dir().ok();
    let locations = Locations::discover(cwd.as_deref(), codex, claude);
    let claude_settings = settings.or_else(|| {
        locations
            .home
            .as_ref()
            .map(|home| home.join(".claude/settings.json"))
    });
    let files = Files {
        locations,
        claude_settings,
    };
    let mut report = run(
        &wiring,
        &files,
        agent.as_deref(),
        apply,
        &host.join(repair::BACKUP_DIRECTORY),
    );
    report.token_file = Some(store.path().to_path_buf());
    record(
        &host,
        &report,
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    let failed = report.files.iter().any(|file| {
        matches!(
            file.state,
            "contended" | "write_failed" | "parse_error" | "refused_loose_permissions"
        )
    });
    if json {
        println!("{}", serde_json::to_string(&report).unwrap_or_default());
    } else {
        print_text(&report, &wiring);
    }
    if failed {
        crate::exit_status::FAILED
    } else {
        crate::exit_status::SUCCESS
    }
}

fn valid_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn print_text(report: &Report, wiring: &Wiring) {
    println!(
        "front-door wiring ({}): endpoint 127.0.0.1:{}, token delivery {}",
        report.mode, report.port, report.token_delivery
    );
    for file in &report.files {
        println!(
            "{} {}: {}{}",
            file.agent,
            file.file.display(),
            file.state,
            file.detail
                .as_deref()
                .map(|detail| format!(" ({detail})"))
                .unwrap_or_default()
        );
        for change in &file.changes {
            println!(
                "  {} {}: {}{}",
                change.entry,
                change.action,
                change.state,
                change
                    .reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default()
            );
        }
        if let Some(backup) = &file.backup {
            println!("  backup: {}", backup.display());
        }
        if !file.diff.is_empty() {
            println!("{}", file.diff.trim_end());
        }
    }
    if report.mode == "check" && report.changed > 0 {
        println!("Nothing was written. Re-run with --apply to write exactly the diff above.");
    }
    if wiring.literal_token.is_none() {
        println!(
            "The entries read ${TOKEN_ENV}: export it where the agent starts, for example \
             `export {TOKEN_ENV}=$(cat \"$(aethyme mcp front-door token path)\")`."
        );
    }
    println!(
        "Start the front door with `aethyme mcp front-door start`; changed entries apply at the next agent start."
    );
}
