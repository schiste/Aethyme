//! MCP service entries: `<host state>/mcp/services.toml` for the host and an
//! optional `.aethyme/mcp.toml` per repository.
//!
//! ```toml
//! schema = 1
//!
//! [[servers]]
//! name = "example-server"
//! mode = "shared"              # or "direct" (the default): one per agent
//! transport = "stdio"          # or "http"
//! argv = ["pnpm", "exec", "example-server", "--stdio"]
//! cwd = "/srv/example"         # host file: absolute; repository file: relative to the main checkout
//! env_file = ".env.staging"    # relative to cwd; KEY=VALUE lines, never a shell
//! env_inherit = "default"      # or "none": PATH, HOME, locale, TMPDIR, XDG_* ...
//! env_allow = ["API_URL"]      # more names passed through from the caller
//! source = "/srv/example/src"  # its content identity is part of the key
//! flavour = "staging"
//! allow_cached = false         # unpinned npx/npm exec may use npm's cache
//! require_client_features = false # true: never shared (roots, sampling, elicitation)
//! require_argv = ["--stdio"]   # elements argv must contain (e.g. an isolation flag)
//! http_path = "/mcp"           # transport = "http" only: where the server answers
//! http_auth = "bearer_env:MCP_TOKEN" # http only, required: or "bearer_file:--token-file", "none"
//! http_unauthenticated = false # true is required with http_auth = "none"
//! front_door_upstream = "process" # stdio only: the front door runs one process per session
//! ```
//!
//! `require_argv` is a presence check: each listed element must appear in
//! `argv` exactly, and a later contradicting form of a listed `--flag`
//! (`--flag=false`, `--flag=0`, `--flag=no`, `--flag=off`, `--no-flag`) is
//! refused. It does not understand the server's own option syntax beyond
//! that.
//!
//! A `transport = "http"` server is started with `{port}` in `argv` replaced
//! by a loopback port, also exported as `AETHYME_MCP_PORT`, and must answer
//! streamable HTTP on `127.0.0.1:<port><http_path>`. Shared, it must keep
//! one MCP session per HTTP client: the owner lists the server's isolation
//! flag (for example `--isolated`) in `argv` and in `require_argv`, so an
//! edit that drops it is refused rather than silently shared.
//!
//! Every path must name a stable copy. An entry whose `cwd`, `source`,
//! `env_file` or path-like `argv` element (absolute, relative with a `/`, or
//! the value of `--option=/path`) lies inside a broker session worktree is
//! refused: sessions are cleaned up, and the configuration would break with
//! them. Run from a session worktree, `connect` finds that worktree's copy by
//! itself (see [`super::key`]).
//!
//! Trust: a host entry always wins over a repository entry of the same name
//! (the repository entry is ignored and counted). Repository entries may only
//! name paths inside their repository, and run only once the host has trusted
//! the exact file with `aethyme mcp trust` (see [`super::trust`]).
//!
//! `argv` is visible to every local user in `ps`; keep credentials in
//! `env_file`.

use super::checkouts::{Checkouts, canonical_or_lexical};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod argv;
mod http_auth;
mod load;
mod loaded;
mod parse;
mod sources;
mod validate;

pub use argv::{path_like_arguments, required_argv_problem};
use load::file_error;
pub use load::load;
pub use parse::{parse_and_validate, parse_and_validate_only};
pub use sources::{inherited_by_default, repository_anchor};
use validate::validate_entry;

/// The host file, relative to the host state directory.
pub const HOST_FILE: &str = "mcp/services.toml";

/// The repository file, relative to a checkout's top level.
pub const REPOSITORY_FILE: &str = ".aethyme/mcp.toml";

/// The only schema this build reads.
pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServicesFile {
    schema: u32,
    #[serde(default)]
    servers: Vec<RawEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    name: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    transport: Transport,
    argv: Vec<String>,
    cwd: Option<String>,
    env_file: Option<String>,
    #[serde(default)]
    env_inherit: EnvInherit,
    #[serde(default)]
    env_allow: Vec<String>,
    source: Option<String>,
    flavour: Option<String>,
    #[serde(default)]
    allow_cached: bool,
    #[serde(default)]
    require_client_features: bool,
    #[serde(default)]
    require_argv: Vec<String>,
    http_path: Option<String>,
    http_auth: Option<String>,
    #[serde(default)]
    http_unauthenticated: bool,
    /// `"process"`: the front door runs this stdio server as one process per
    /// front-door session instead of through the shared hub (see
    /// [`super::front_door_host`]).
    front_door_upstream: Option<String>,
    // Managed servers (see [`super::managed`]); host file only.
    #[serde(default)]
    managed: bool,
    #[serde(default)]
    match_packages: Vec<String>,
    #[serde(default)]
    match_executables: Vec<String>,
    repair: Option<super::managed::RepairMode>,
    args: Option<super::managed::ArgsMode>,
    #[serde(default)]
    base_args: Vec<String>,
}

/// How an HTTP server authenticates its clients. With a bearer mode a
/// random token is made for every start and handed to the server through
/// the named environment variable, or written to a private (0600) file
/// whose path follows the named flag; the bridge sends it as
/// `Authorization: Bearer`. There is deliberately no form that puts the
/// token itself in argv: argv is readable by every local user (`ps`), the
/// very users the token keeps out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HttpAuth {
    None,
    BearerEnv { name: String },
    BearerFile { flag: String },
}

/// Whether agents may share one server (`shared`, through the hub once it
/// exists) or each get their own (`direct`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Shared,
    #[default]
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    #[default]
    Stdio,
    Http,
}

/// Which caller variables a server gets before `env_allow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvInherit {
    /// [`DEFAULT_INHERITED`] and every `LC_*` and `XDG_*` variable.
    #[default]
    Default,
    /// Nothing: only `env_allow` and the env file.
    None,
}

/// Variables a server inherits unless `env_inherit = "none"`. `LC_*` and
/// `XDG_*` variables are inherited too.
pub const DEFAULT_INHERITED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "TMPDIR", "TZ",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Host,
    Repository,
}

/// The repository a repository-scoped entry belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepositoryAnchor {
    /// The main checkout: the stable copy every relative path is anchored to.
    pub main_root: PathBuf,
    /// Host-unique repository identity (the broker's repository key).
    pub identity: String,
}

/// A validated entry. Every path is absolute; `argv[0]` is resolved later,
/// against the caller's `PATH`, by [`super::resolve`].
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub scope: Scope,
    pub mode: Mode,
    pub transport: Transport,
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env_file: Option<PathBuf>,
    pub env_inherit: EnvInherit,
    pub env_allow: Vec<String>,
    pub source: Option<PathBuf>,
    pub flavour: String,
    pub allow_cached: bool,
    /// The server needs client features (roots, sampling, elicitation) the
    /// shared hub never offers: always start it privately.
    pub require_client_features: bool,
    /// Elements `argv` must contain; validation refuses the entry otherwise.
    pub require_argv: Vec<String>,
    /// Where an HTTP server answers (`transport = "http"` only).
    pub http_path: Option<String>,
    /// How an HTTP server authenticates clients (`transport = "http"` only).
    pub http_auth: Option<HttpAuth>,
    /// The front door runs a shared stdio server as one process per session
    /// (`front_door_upstream = "process"`), never through the hub.
    pub front_door_process: bool,
    pub repository: Option<RepositoryAnchor>,
    pub config_path: PathBuf,
    /// Host entries are trusted; repository entries once the host trusted
    /// the exact file.
    pub trusted: bool,
    /// Set when the host file marks the entry managed (see [`super::managed`]).
    pub managed: Option<super::managed::ManagedSpec>,
}

/// One refused file or entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigError {
    pub file: PathBuf,
    pub entry: Option<String>,
    pub field: Option<&'static str>,
    pub code: &'static str,
    pub message: String,
}

/// A file that was looked for, and whether it was found.
#[derive(Debug, Clone, Serialize)]
pub struct FileStatus {
    pub scope: Scope,
    pub path: PathBuf,
    pub present: bool,
}

/// The repository file's trust state.
#[derive(Debug, Clone, Serialize)]
pub struct RepositoryTrust {
    pub path: PathBuf,
    pub identity: String,
    pub sha256: String,
    pub trusted: bool,
}

/// Everything loaded for one caller: valid entries, refusals, and the files.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Loaded {
    pub entries: Vec<Entry>,
    pub errors: Vec<ConfigError>,
    pub files: Vec<FileStatus>,
    /// Repository entries ignored because a host entry has the same name.
    pub shadowed: Vec<String>,
    pub repository_trust: Option<RepositoryTrust>,
}

/// Where the files are, for one caller.
pub struct Sources {
    /// `<host state>/mcp/services.toml`, when the host state directory exists.
    pub host_file: Option<PathBuf>,
    /// The caller's checkout (`.aethyme/mcp.toml` is read from it) with its
    /// repository anchor, when the caller is inside one.
    pub repository: Option<(PathBuf, RepositoryAnchor)>,
    /// Digests of the repository file the host trusts.
    pub trusted_digests: Vec<String>,
}
