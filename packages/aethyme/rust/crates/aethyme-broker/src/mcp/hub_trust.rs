//! The trust model of a hub that runs outside every agent sandbox (the
//! launchd agent, see [`super::hub_service`]).
//!
//! Such a hub must never run an argv, cwd or environment a client sent: a
//! sandboxed agent could then have it run any command with the user's full
//! privileges. Instead a client names a server (`attach_by_name`: a name,
//! the scope it expects, the repository checkout it works in) and the hub
//!
//! 1. refuses the peer unless it is the hub's own user and not sandboxed
//!    ([`PeerInspector`]; fail closed when the process cannot be identified or
//!    the sandbox probe is missing or fails);
//! 2. loads the configuration itself, from the host state directory and the
//!    named repository checkout ([`HostResolver`]);
//! 3. accepts only an entry that is trusted: a host entry (the host state
//!    directory is the owner's, and is checked to be private to the user) or a
//!    repository entry whose file digest the owner trusted with `aethyme mcp
//!    trust`; a changed file is a different digest and is refused;
//! 4. resolves argv, cwd and environment from that entry and the hub's own
//!    environment, and recomputes the upstream key.
//!
//! Where the trusted state lives: `<host state>/mcp/services.toml` (host
//! entries) and `<host state>/mcp/trusted-repositories.json` (trusted
//! repository digests). Both sit in the owner's host state directory
//! (`~/Library/Application Support/Aethyme` on macOS), outside every agent
//! workspace and outside the paths agent sandboxes open for writing; the hub
//! refuses to read them unless the directory and files belong to its user and
//! are not group or world writable.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use super::checkouts::GitCheckouts;
use super::config::{self, HttpAuth, Scope, Sources, Transport};
use super::identity::{self, DEFAULT_LIMITS};
use super::key::{self, Caller};
use super::{secret, trust};
use crate::sandbox_context::AuditToken;

/// Fields a client may not send on the by-name path: each is something the
/// hub resolves itself.
const FORBIDDEN_FIELDS: [&str; 8] = [
    "argv",
    "cwd",
    "env",
    "key",
    "transport",
    "path",
    "auth",
    "entry",
];

/// A refusal: a stable code the client sees, and a detail for the hub log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: String,
}

fn refuse(code: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal {
        code,
        detail: detail.into(),
    }
}

// ── the peer ───────────────────────────────────────────────────────────────

/// Decide whether the process at the other end of a hub connection may
/// attach by name. A seam: production asks the kernel, tests answer.
pub trait PeerInspector: Send + Sync + std::fmt::Debug {
    /// `Ok` for the hub's own user outside any sandbox, else a stable code.
    fn inspect(&self, stream: &UnixStream, hub_uid: u32) -> Result<(), &'static str>;
}

/// The kernel's answers: `getpeereid`, `LOCAL_PEERTOKEN` and
/// `sandbox_check_by_audit_token`.
#[derive(Debug, Clone, Copy)]
pub struct SystemPeers;

impl PeerInspector for SystemPeers {
    fn inspect(&self, stream: &UnixStream, hub_uid: u32) -> Result<(), &'static str> {
        let _span = crate::phase_telemetry::span("mcp_hub_peer_check");
        judge(
            hub_uid,
            super::hub::peer_uid(stream),
            peer_token(stream),
            crate::sandbox_context::token_sandboxed,
        )
    }
}

/// The peer verdict from what the kernel said. Fail closed at every step: a
/// peer that cannot be identified, a sandbox probe that is missing or
/// errors, are all refusals. The sandbox is asked about the audit token (pid
/// version included), never a bare pid, and the token's effective uid must
/// agree with `getpeereid`.
pub fn judge(
    hub_uid: u32,
    peer_uid: io::Result<u32>,
    peer_token: io::Result<AuditToken>,
    sandboxed: impl FnOnce(&AuditToken) -> Result<bool, &'static str>,
) -> Result<(), &'static str> {
    let uid = peer_uid.map_err(|_| "peer_unidentified")?;
    if uid != hub_uid {
        return Err("peer_uid_mismatch");
    }
    let token = peer_token.map_err(|_| "peer_unidentified")?;
    // `val[1]` is the effective uid, `val[5]` the pid.
    if token[1] != uid || token[5] == 0 {
        return Err("peer_unidentified");
    }
    match sandboxed(&token)? {
        false => Ok(()),
        true => Err("peer_sandboxed"),
    }
}

/// Whether a hub judges its peers. The launchd hub always does (where the
/// kernel cannot answer, the check fails closed and nothing attaches). A hub
/// an unsandboxed `connect` started does where the sandbox can be queried,
/// which is macOS only: elsewhere `current_process_sandboxed` is always
/// false, and installing the check would refuse every attach of a hub that
/// never had one.
pub fn hub_checks_peers(launchd: bool, sandboxed: bool) -> bool {
    launchd || (cfg!(target_os = "macos") && !sandboxed)
}

/// The audit token (`LOCAL_PEERTOKEN`) of the process that connected `stream`.
#[cfg(target_os = "macos")]
pub(crate) fn peer_token(stream: &UnixStream) -> io::Result<AuditToken> {
    use std::os::fd::AsRawFd;
    /// `SOL_LOCAL` and `LOCAL_PEERTOKEN` of `<sys/un.h>`.
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERTOKEN: libc::c_int = 0x006;
    let mut token: AuditToken = [0; 8];
    let mut length = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: the descriptor is an open socket owned by `stream` for this
    // call; `token` and `length` are valid, writable and sized for an
    // `audit_token_t` (eight 32-bit values).
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            SOL_LOCAL,
            LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize != std::mem::size_of_val(&token) {
        return Err(io::Error::other("a short audit token"));
    }
    Ok(token)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn peer_token(_stream: &UnixStream) -> io::Result<AuditToken> {
    Err(io::Error::other("peer tokens are read on macOS only"))
}

// ── the request ────────────────────────────────────────────────────────────

/// What a client may say on the by-name path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByName {
    pub name: String,
    /// The checkout the client works in (repository entries and the server's
    /// working directory when the entry has none).
    pub repo_root: Option<PathBuf>,
    /// The scope the client expects the entry to have.
    pub scope: Option<Scope>,
    pub from_worktree: bool,
}

impl ByName {
    /// Parse an `attach_by_name` hello. Anything that would be a command is
    /// refused rather than ignored, so a confused or hostile client is told.
    pub fn from_hello(hello: &Value) -> Result<Self, &'static str> {
        if FORBIDDEN_FIELDS
            .iter()
            .any(|field| hello.get(field).is_some())
        {
            return Err("client_commands_refused");
        }
        let name = hello
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.is_empty() && name.len() <= 128 && name.chars().all(|c| !c.is_control())
            })
            .ok_or("invalid_attach")?
            .to_string();
        let repo_root = match hello.get("repo_root") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let path = Path::new(value.as_str().ok_or("invalid_attach")?);
                if !path.is_absolute() || path.as_os_str().len() > 4096 {
                    return Err("invalid_attach");
                }
                Some(path.to_path_buf())
            }
        };
        let scope = match hello.get("scope").and_then(Value::as_str) {
            None => None,
            Some("host") => Some(Scope::Host),
            Some("repository") => Some(Scope::Repository),
            Some(_) => return Err("invalid_attach"),
        };
        let from_worktree = match hello.get("from_worktree") {
            None => false,
            Some(value) => value.as_bool().ok_or("invalid_attach")?,
        };
        Ok(Self {
            name,
            repo_root,
            scope,
            from_worktree,
        })
    }
}

/// What the hub resolved for a request: everything it will run.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub key: String,
    pub name: String,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub http: Option<(String, HttpAuth)>,
}

/// Turns a by-name request into a trusted spec. A seam: production reads the
/// host's configuration, tests may substitute.
pub trait TrustedResolver: Send + Sync + std::fmt::Debug {
    fn resolve(&self, request: &ByName) -> Result<Resolved, Refusal>;
}

/// What a name means to a hub that resolves configuration itself. (Who may
/// attach is the hub's `peers` setting, checked for every attach.)
#[derive(Debug, Clone)]
pub struct TrustedAttach {
    pub resolver: Arc<dyn TrustedResolver>,
}

impl TrustedAttach {
    /// This host's configuration, read with the hub's own environment.
    pub fn production() -> Self {
        Self {
            resolver: Arc::new(HostResolver::from_environment()),
        }
    }
}

// ── the host's configuration ───────────────────────────────────────────────

/// Resolves by-name requests from the host state directory.
#[derive(Debug, Clone)]
pub struct HostResolver {
    /// The host state directory (`<state>/mcp` holds the files).
    state_dir: Option<PathBuf>,
    /// The hub's own environment: the "caller" of every server it starts.
    environment: Vec<(OsString, OsString)>,
    uid: u32,
}

impl HostResolver {
    pub fn from_environment() -> Self {
        Self::new(
            crate::host_state::default_host_state_dir(),
            std::env::vars_os().collect(),
            crate::service::transport::owner(),
        )
    }

    pub fn new(
        state_dir: Option<PathBuf>,
        environment: Vec<(OsString, OsString)>,
        uid: u32,
    ) -> Self {
        Self {
            state_dir,
            environment,
            uid,
        }
    }

    fn variable(&self, name: &str) -> Option<&OsString> {
        self.environment
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// The directory and files the trust decision rests on must belong to
    /// the hub's user and not be writable by anyone else.
    fn check_trusted_state(&self, mcp_dir: &Path) -> Result<(), Refusal> {
        for (path, kind) in [
            (mcp_dir.to_path_buf(), Kind::Directory),
            (mcp_dir.join("services.toml"), Kind::File),
            (mcp_dir.join(trust::TRUST_FILE), Kind::File),
        ] {
            private_to_owner(&path, kind, self.uid)
                .map_err(|detail| refuse("trust_store_unsafe", detail))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Directory,
    File,
}

/// `Ok` when `path` is absent, or is a real file or directory of `uid` that
/// no other user can write.
fn private_to_owner(path: &Path, kind: Kind, uid: u32) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let right_kind = match kind {
        Kind::Directory => metadata.is_dir(),
        Kind::File => metadata.is_file(),
    };
    if !right_kind {
        return Err(format!(
            "{} is not a plain {}",
            path.display(),
            match kind {
                Kind::Directory => "directory",
                Kind::File => "file",
            }
        ));
    }
    if metadata.uid() != uid {
        return Err(format!("{} belongs to another user", path.display()));
    }
    if metadata.mode() & 0o022 != 0 {
        return Err(format!("{} is writable by group or others", path.display()));
    }
    Ok(())
}

/// The session worktree roots of the repository whose main checkout is
/// `main_root`, and the directory that holds every repository's roots.
fn session_roots(main_root: &Path) -> Vec<PathBuf> {
    let plan = crate::verification::default_worktree_root_plan(main_root);
    let mut roots = Vec::new();
    for (root, source) in crate::broker::lifecycle::worktree_root_candidates_for(&plan) {
        let root = root.canonicalize().unwrap_or(root);
        // A host-wide worktree volume holds every repository's roots: all of
        // it is session-writable. A repository-local fallback does not.
        if !matches!(source, crate::WorktreeRootSource::RepositoryFallback)
            && let Some(parent) = root.parent()
        {
            roots.push(parent.to_path_buf());
        }
        roots.push(root);
    }
    roots
}

fn inside_any(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

/// The main checkout of the repository the client says it works in, found
/// without asking Git anything in a directory the client named: a session
/// worktree is writable by a sandboxed agent, and a Git run there would read
/// its `.git` and repository configuration. The client's directory only
/// *names* a repository: `.git` must be a plain directory (a main checkout)
/// or a `gitdir:` file whose target is `<common>/worktrees/<name>` of a main
/// checkout, outside every session root, and whose own `gitdir` file points
/// back at that `.git` file (a link a sandbox cannot forge, because it lives
/// in the main repository). Everything the hub then reads or runs is in the
/// main checkout.
fn main_checkout(candidate: &Path) -> Result<PathBuf, Refusal> {
    let invalid = |detail: String| refuse("invalid_repository", detail);
    let canonical = candidate
        .canonicalize()
        .map_err(|error| invalid(format!("{}: {error}", candidate.display())))?;
    let dot_git = canonical.join(".git");
    let metadata = std::fs::symlink_metadata(&dot_git)
        .map_err(|_| invalid(format!("{} is not a Git checkout", canonical.display())))?;
    if metadata.is_dir() {
        // A main checkout. A `.git` directory inside a session root is forged.
        if inside_any(&canonical, &session_roots(&canonical)) {
            return Err(refuse(
                "session_worktree_refused",
                format!("{} is inside a session worktree root", canonical.display()),
            ));
        }
        return Ok(canonical);
    }
    if !metadata.is_file() {
        return Err(invalid(format!(
            "{} is not a plain file",
            dot_git.display()
        )));
    }
    let text = std::fs::read_to_string(&dot_git)
        .map_err(|error| invalid(format!("{}: {error}", dot_git.display())))?;
    let named = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(|path| PathBuf::from(path.trim()))
        .ok_or_else(|| invalid(format!("{} has no gitdir line", dot_git.display())))?;
    let named = if named.is_absolute() {
        named
    } else {
        canonical.join(named)
    };
    let admin = named
        .canonicalize()
        .map_err(|error| invalid(format!("{}: {error}", named.display())))?;
    let common = admin
        .parent()
        .filter(|parent| parent.file_name().is_some_and(|name| name == "worktrees"))
        .and_then(Path::parent)
        .ok_or_else(|| invalid(format!("{} is not a worktree gitdir", admin.display())))?
        .to_path_buf();
    let main_root = common
        .parent()
        .ok_or_else(|| invalid("the common directory has no parent".into()))?
        .to_path_buf();
    // The gitdir sits in the main repository, never in the client's checkout
    // or a session worktree.
    let roots = session_roots(&main_root);
    if admin.starts_with(&canonical) || inside_any(&admin, &roots) || inside_any(&main_root, &roots)
    {
        return Err(refuse(
            "session_worktree_refused",
            format!(
                "the gitdir {} is inside a checkout the client controls",
                admin.display()
            ),
        ));
    }
    let main_git = main_root.join(".git");
    let real_common = std::fs::symlink_metadata(&main_git)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .and_then(|_| main_git.canonicalize().ok());
    if real_common.as_deref() != Some(common.as_path()) {
        return Err(invalid(format!(
            "{} is not the main checkout's Git directory",
            common.display()
        )));
    }
    let backlink = std::fs::read_to_string(admin.join("gitdir"))
        .ok()
        .and_then(|text| PathBuf::from(text.trim()).canonicalize().ok());
    if backlink.as_deref() != dot_git.canonicalize().ok().as_deref() {
        return Err(invalid(format!(
            "{} does not link back to {}",
            admin.display(),
            dot_git.display()
        )));
    }
    Ok(main_root)
}

/// Refuse a path the trusted entry would use (cwd, env file, source or a
/// path in argv) when it, after resolving symlinks, lies in a session
/// worktree root, or in a checkout whose `.git` points inside the checkout
/// itself (a gitdir a sandbox could have written).
fn refuse_writable_path(path: &Path, roots: &[PathBuf]) -> Result<(), Refusal> {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if inside_any(&resolved, roots) {
        return Err(refuse(
            "session_worktree_refused",
            format!("{} is inside a session worktree root", resolved.display()),
        ));
    }
    for ancestor in resolved.ancestors() {
        let dot_git = ancestor.join(".git");
        let Ok(metadata) = std::fs::symlink_metadata(&dot_git) else {
            continue;
        };
        if metadata.is_file()
            && let Ok(text) = std::fs::read_to_string(&dot_git)
            && let Some(named) = text.lines().next().and_then(|l| l.strip_prefix("gitdir:"))
        {
            let named = PathBuf::from(named.trim());
            let named = if named.is_absolute() {
                named
            } else {
                ancestor.join(named)
            };
            let named = named.canonicalize().unwrap_or(named);
            if named.starts_with(ancestor) || inside_any(&named, roots) {
                return Err(refuse(
                    "session_worktree_refused",
                    format!(
                        "{} is a checkout with a gitdir it controls",
                        ancestor.display()
                    ),
                ));
            }
        }
        if metadata.is_dir() || metadata.is_file() {
            break;
        }
    }
    Ok(())
}

impl HostResolver {
    /// Every directory a session on this host is known to write, whatever
    /// repository a request names: the `worktrees` directory of each host
    /// state directory this host could use (the hub's own, the environment's
    /// and the platform defaults), and the session roots of every repository
    /// the owner has trusted (their trust records name the files).
    pub(crate) fn host_session_roots(&self, mcp_dir: &Path) -> Vec<PathBuf> {
        let _span = crate::phase_telemetry::span("mcp_hub_host_session_roots");
        let (mut states, _) = crate::host_state::host_directory_candidates();
        states.extend(self.state_dir.clone());
        let mut roots: Vec<PathBuf> = states
            .into_iter()
            .map(|state| super::checkouts::canonical_or_lexical(&state.join("worktrees")))
            .collect();
        for file in trust::recorded_paths(mcp_dir) {
            // `<repository>/.aethyme/mcp.toml`, and only a main checkout: a
            // `.git` file would name a worktree the client could control.
            let Some(root) = file.parent().and_then(Path::parent) else {
                continue;
            };
            let is_main_checkout = std::fs::symlink_metadata(root.join(".git"))
                .is_ok_and(|metadata| metadata.is_dir());
            if !is_main_checkout {
                continue;
            }
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            if !inside_any(&root, &roots) {
                roots.extend(session_roots(&root));
            }
        }
        roots.sort();
        roots.dedup();
        roots
    }
}

impl TrustedResolver for HostResolver {
    fn resolve(&self, request: &ByName) -> Result<Resolved, Refusal> {
        let _span = crate::phase_telemetry::span("mcp_hub_trusted_resolve");
        let state_dir = self
            .state_dir
            .as_deref()
            .ok_or_else(|| refuse("host_state_unavailable", "no host state directory"))?;
        let mcp_dir = state_dir.join(super::HOST_DIRECTORY);
        self.check_trusted_state(&mcp_dir)?;
        if request.from_worktree {
            return Err(refuse(
                "worktree_copy_refused",
                "a hub outside the sandbox never runs a session worktree's copy",
            ));
        }
        // The client's directory only names a repository: the hub works in
        // that repository's main checkout.
        let repository = match request.repo_root.as_deref() {
            Some(candidate) => {
                let main_root = main_checkout(candidate)?;
                match config::repository_anchor(&main_root) {
                    Some((root, anchor)) if root == main_root => Some((root, anchor)),
                    _ => {
                        return Err(refuse(
                            "invalid_repository",
                            format!("{} is not a Git checkout", main_root.display()),
                        ));
                    }
                }
            }
            None => None,
        };
        // The named repository's session roots, and every other place a
        // session on this host can write: host entries name no repository,
        // and their paths are checked all the same.
        let mut roots = repository
            .as_ref()
            .map(|(root, _)| session_roots(root))
            .unwrap_or_default();
        roots.extend(self.host_session_roots(&mcp_dir));
        if inside_any(
            &mcp_dir.canonicalize().unwrap_or_else(|_| mcp_dir.clone()),
            &roots,
        ) {
            return Err(refuse(
                "trust_store_unsafe",
                "the host state's mcp directory is inside a session worktree root",
            ));
        }
        let trusted_digests = repository
            .as_ref()
            .map(|(_, anchor)| trust::trusted_digests(&mcp_dir, &anchor.identity))
            .unwrap_or_default();
        let main_root = repository.as_ref().map(|(root, _)| root.clone());
        let sources = Sources {
            host_file: Some(state_dir.join(config::HOST_FILE)),
            repository,
            trusted_digests,
        };
        let checkouts = GitCheckouts;
        let loaded = {
            let _span = crate::phase_telemetry::span("mcp_hub_trusted_config_load");
            config::load(&sources, &checkouts, Some(request.name.as_str()))
        };
        let Some(entry) = loaded.find(&request.name) else {
            let errors: Vec<String> = loaded
                .errors_for(&request.name)
                .map(ToString::to_string)
                .collect();
            return Err(if errors.is_empty() {
                refuse(
                    "unknown_entry",
                    format!("no entry named {:?}", request.name),
                )
            } else {
                refuse("invalid_entry", errors.join("; "))
            });
        };
        if request.scope.is_some_and(|scope| scope != entry.scope) {
            return Err(refuse(
                "config_scope_mismatch",
                format!(
                    "{:?} is not defined in the scope the client named",
                    request.name
                ),
            ));
        }
        if !entry.trusted {
            return Err(refuse(
                "untrusted_server_entry",
                format!(
                    "{} is not trusted on this host (run `aethyme mcp trust` in the repository; \
                     any change to the file needs trust again)",
                    entry.config_path.display()
                ),
            ));
        }
        if entry.mode != super::config::Mode::Shared {
            return Err(refuse(
                "entry_not_shared",
                "the entry is not mode = \"shared\"",
            ));
        }
        if entry.require_client_features {
            return Err(refuse(
                "client_features_required",
                "the entry needs client features the hub never offers",
            ));
        }
        if let Some((code, message)) =
            config::required_argv_problem(&entry.argv, &entry.require_argv)
        {
            return Err(refuse(code, message));
        }
        let mcp_secret = secret::load_or_create(&mcp_dir)
            .map_err(|error| refuse("key_secret_unavailable", error.to_string()))?;
        // A repository entry works in the main checkout, a host entry in HOME:
        // never in the directory the client named.
        let cwd = match (entry.scope, &main_root) {
            (Scope::Repository, Some(root)) => root.clone(),
            _ => self
                .variable("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| mcp_dir.clone()),
        };
        let caller = Caller {
            cwd,
            path_env: self.variable("PATH").cloned(),
            npm_cache: super::resolve::npm_cache_dir(
                self.variable("npm_config_cache").map(OsString::as_os_str),
                self.variable("HOME").map(OsString::as_os_str),
            ),
            from_worktree: false,
            env: self.environment.clone(),
            key_secret: mcp_secret,
            key_secret_error: None,
            identity_cache: Some(mcp_dir.join(identity::CACHE_DIRECTORY)),
            limits: DEFAULT_LIMITS,
        };
        let plan = key::plan(entry, &caller, &checkouts)
            .map_err(|failure| refuse(failure.code, failure.message))?;
        if plan.copy.kind != key::CopyKind::Stable {
            return Err(refuse(
                "worktree_copy_refused",
                "the plan chose a session worktree's copy",
            ));
        }
        // Everything the server would read or run must be outside every
        // directory a session can write.
        refuse_writable_path(&plan.cwd, &roots)?;
        if let Some(path) = &plan.env_file {
            refuse_writable_path(path, &roots)?;
        }
        if let Some(path) = &plan.source {
            refuse_writable_path(path, &roots)?;
        }
        for path in config::path_like_arguments(&plan.resolution.argv, Some(&plan.cwd)) {
            refuse_writable_path(&path, &roots)?;
        }
        if !plan.resolution.resolved {
            return Err(refuse(
                plan.resolution.reason.unwrap_or("unresolved"),
                plan.resolution.message.clone().unwrap_or_default(),
            ));
        }
        if !plan.key_complete {
            return Err(refuse(
                "key_incomplete",
                "an identity of the server is missing",
            ));
        }
        super::connect::preflight(&plan).map_err(|message| refuse("preflight_failed", message))?;
        let mut env = Vec::new();
        for (name, value) in &plan.environment.0 {
            match (name.to_str(), value.to_str()) {
                (Some(name), Some(value)) => env.push((name.to_string(), value.to_string())),
                _ => return Err(refuse("non_utf8_environment", "")),
            }
        }
        let http = match (&entry.http_path, &entry.http_auth) {
            (Some(path), Some(auth)) if plan.transport == Transport::Http => {
                Some((path.clone(), auth.clone()))
            }
            _ => None,
        };
        Ok(Resolved {
            key: plan.key.clone(),
            name: plan.name.clone(),
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env,
            http,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HUB: u32 = 501;

    /// A token as the kernel gives it: euid in slot 1, pid in slot 5.
    fn token(euid: u32, pid: u32) -> io::Result<AuditToken> {
        Ok([0, euid, 20, euid, 20, pid, 100, 7])
    }

    fn unsandboxed(_token: &AuditToken) -> Result<bool, &'static str> {
        Ok(false)
    }

    #[test]
    fn a_peer_is_accepted_only_as_the_hubs_own_user_outside_any_sandbox() {
        assert_eq!(judge(HUB, Ok(HUB), token(HUB, 4242), unsandboxed), Ok(()));
        assert_eq!(
            judge(HUB, Ok(HUB), token(HUB, 4242), |_| Ok(true)),
            Err("peer_sandboxed")
        );
        assert_eq!(
            judge(HUB, Ok(502), token(502, 4242), unsandboxed),
            Err("peer_uid_mismatch")
        );
        assert_eq!(
            judge(HUB, Ok(0), token(0, 4242), unsandboxed),
            Err("peer_uid_mismatch"),
            "not even root"
        );
    }

    #[test]
    fn the_sandbox_is_asked_about_the_whole_audit_token() {
        let seen = std::cell::RefCell::new(None);
        let probe = |token: &AuditToken| {
            *seen.borrow_mut() = Some(*token);
            Ok(false)
        };
        judge(HUB, Ok(HUB), token(HUB, 4242), probe).unwrap();
        // The pid version (slot 7) reaches the probe, so a recycled pid is a
        // different process.
        assert_eq!(seen.borrow().unwrap()[7], 7);
        assert_eq!(seen.borrow().unwrap()[5], 4242);
    }

    #[test]
    fn every_unknown_about_the_peer_refuses() {
        let broken_uid = || -> io::Result<u32> { Err(io::Error::other("no")) };
        let broken_token = || -> io::Result<AuditToken> { Err(io::Error::other("no")) };
        assert_eq!(
            judge(HUB, broken_uid(), token(HUB, 4242), unsandboxed),
            Err("peer_unidentified")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), broken_token(), unsandboxed),
            Err("peer_unidentified")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), token(HUB, 0), unsandboxed),
            Err("peer_unidentified"),
            "pid 0 names nobody"
        );
        assert_eq!(
            judge(HUB, Ok(HUB), token(502, 4242), unsandboxed),
            Err("peer_unidentified"),
            "a token whose euid disagrees with getpeereid"
        );
        assert_eq!(
            judge(HUB, Ok(HUB), token(HUB, 4242), |_| Err(
                "sandbox_check_unavailable"
            )),
            Err("sandbox_check_unavailable")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), token(HUB, 4242), |_| Err(
                "sandbox_check_failed"
            )),
            Err("sandbox_check_failed")
        );
        // The probe is not even asked about a peer of another user.
        assert_eq!(
            judge(HUB, Ok(502), token(502, 4242), |_| panic!("asked")),
            Err("peer_uid_mismatch")
        );
    }

    #[test]
    fn the_real_probe_sees_a_unix_peer_in_this_process() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let uid = super::super::hub::peer_uid(&ours).unwrap();
        assert_eq!(uid, crate::service::transport::owner());
        #[cfg(target_os = "macos")]
        {
            let token = peer_token(&ours).unwrap();
            assert_eq!(token[5], std::process::id());
            assert_eq!(token[1], uid);
            // Whatever this runner's sandbox state, the token probe answers
            // and agrees with the self probe.
            let sandboxed = crate::sandbox_context::token_sandboxed(&token).unwrap();
            assert_eq!(sandboxed, crate::sandbox_context::probe_self_for_test());
            let verdict = SystemPeers.inspect(&ours, uid);
            assert_eq!(verdict.is_err(), sandboxed, "{verdict:?}");
        }
        drop(theirs);
    }

    /// A real peer that has exited: it connected, the hub accepted, and the
    /// process is gone by the time the verdict is taken (the pid may be
    /// recycled by anyone). The socketpair of the test above cannot show
    /// this: its peer is this live process.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_peer_process_that_has_exited_is_refused() {
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let mut child = Command::new("/usr/bin/nc")
            .arg("-U")
            .arg(&socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let pid = child.id();
        // Alive: the token names the child, and it is judged like any peer.
        let token = peer_token(&accepted).unwrap();
        assert_eq!(token[5], pid, "the connecting process, not this one");
        let uid = crate::service::transport::owner();
        let alive = SystemPeers.inspect(&accepted, uid);
        assert_eq!(
            alive.is_err(),
            crate::sandbox_context::probe_self_for_test(),
            "{alive:?}: same sandbox state as this runner"
        );
        child.kill().unwrap();
        child.wait().unwrap();
        // Gone: whatever the kernel still reports for the cached token, the
        // hub must not serve it (the pid version no longer names a process).
        let dead = SystemPeers.inspect(&accepted, uid);
        assert!(dead.is_err(), "a peer that exited was accepted: {dead:?}");
    }

    #[test]
    fn a_by_name_hello_carries_no_command() {
        let ok = ByName::from_hello(&json!({
            "name": "fake", "repo_root": "/work/repo", "scope": "repository", "from_worktree": true
        }))
        .unwrap();
        assert_eq!(ok.name, "fake");
        assert_eq!(ok.repo_root, Some(PathBuf::from("/work/repo")));
        assert_eq!(ok.scope, Some(Scope::Repository));
        assert!(ok.from_worktree);
        for field in FORBIDDEN_FIELDS {
            let hello = json!({"name": "fake", field: "x"});
            assert_eq!(
                ByName::from_hello(&hello),
                Err("client_commands_refused"),
                "{field}"
            );
        }
        for bad in [
            json!({}),
            json!({"name": ""}),
            json!({"name": "a\nb"}),
            json!({"name": "a", "repo_root": "relative/path"}),
            json!({"name": "a", "repo_root": 3}),
            json!({"name": "a", "scope": "elsewhere"}),
            json!({"name": "a", "from_worktree": "yes"}),
        ] {
            assert_eq!(ByName::from_hello(&bad), Err("invalid_attach"), "{bad}");
        }
    }

    fn git(directory: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.email=t@example.invalid", "-c", "user.name=t"])
            .args(args)
            .current_dir(directory)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A main checkout with one commit, and a linked worktree of it.
    fn repository_with_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let main = root.join("main");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let linked = root.join("linked");
        git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        (dir, main, linked)
    }

    #[test]
    fn a_linked_worktree_only_names_its_main_checkout() {
        let (_dir, main, linked) = repository_with_worktree();
        assert_eq!(main_checkout(&main).unwrap(), main);
        assert_eq!(main_checkout(&linked).unwrap(), main);
    }

    #[test]
    fn a_gitdir_the_client_controls_is_never_followed() {
        let (dir, main, linked) = repository_with_worktree();
        let root = dir.path().canonicalize().unwrap();
        // `gitdir:` inside the checkout itself, with a config that would run a
        // command.
        let forged = root.join("forged");
        std::fs::create_dir_all(forged.join(".evil/worktrees/x")).unwrap();
        std::fs::write(
            forged.join(".git"),
            format!("gitdir: {}\n", forged.join(".evil/worktrees/x").display()),
        )
        .unwrap();
        std::fs::write(
            forged.join(".evil/config"),
            "[core]\n\tfsmonitor = touch /nonexistent-marker\n",
        )
        .unwrap();
        assert!(main_checkout(&forged).is_err());
        // The real worktree's admin directory, claimed by another directory:
        // the admin directory does not link back to it.
        let borrowed = root.join("borrowed");
        std::fs::create_dir(&borrowed).unwrap();
        let admin = std::fs::read_to_string(linked.join(".git")).unwrap();
        std::fs::write(borrowed.join(".git"), admin).unwrap();
        assert_eq!(
            main_checkout(&borrowed).unwrap_err().code,
            "invalid_repository"
        );
        // A plain directory that is no checkout.
        assert!(main_checkout(&root).is_err());
        // A relative-looking or missing path.
        assert!(main_checkout(&main.join("missing")).is_err());
    }

    #[test]
    fn paths_in_session_roots_or_in_checkouts_with_their_own_gitdir_are_refused() {
        let (dir, main, _linked) = repository_with_worktree();
        let root = dir.path().canonicalize().unwrap();
        let roots = vec![root.join("sessions")];
        std::fs::create_dir_all(root.join("sessions/w/bin")).unwrap();
        assert!(refuse_writable_path(&root.join("sessions/w/bin"), &roots).is_err());
        // A symlink that resolves into a session root is judged by its target.
        std::os::unix::fs::symlink(root.join("sessions/w"), root.join("link")).unwrap();
        assert_eq!(
            refuse_writable_path(&root.join("link/bin"), &roots)
                .unwrap_err()
                .code,
            "session_worktree_refused"
        );
        // A checkout whose `.git` points inside itself.
        let forged = root.join("forged");
        std::fs::create_dir_all(forged.join(".evil")).unwrap();
        std::fs::write(
            forged.join(".git"),
            format!("gitdir: {}\n", forged.join(".evil").display()),
        )
        .unwrap();
        assert!(refuse_writable_path(&forged.join("server.js"), &roots).is_err());
        // The main checkout is fine.
        refuse_writable_path(&main, &roots).unwrap();
    }

    #[test]
    fn hardened_git_ignores_a_repositorys_fsmonitor_and_plain_git_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        let marker = root.join("fsmonitor-ran");
        let hook = root.join("hook.sh");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        git(&root, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
        let status = |root: &Path| {
            crate::git::git_command()
                .args(["status", "--untracked-files=all"])
                .current_dir(root)
                .output()
                .unwrap()
        };
        // Control: without hardening the configured command runs.
        status(&root);
        assert!(marker.exists(), "the control must show the hazard");
        std::fs::remove_file(&marker).unwrap();
        crate::git::with_hardened_git_for_test(|| status(&root));
        assert!(
            !marker.exists(),
            "hardened git ran the repository's fsmonitor"
        );
    }
    #[test]
    fn the_launchd_hub_always_judges_its_peers() {
        for sandboxed in [false, true] {
            assert!(hub_checks_peers(true, sandboxed));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn on_macos_an_unsandboxed_hub_judges_its_peers_and_a_sandboxed_one_does_not() {
        assert!(hub_checks_peers(false, false));
        assert!(!hub_checks_peers(false, true));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn off_macos_a_hub_launch_hub_has_no_peer_check_to_fail_closed() {
        // `peer_token` is an error off macOS: a check installed here would
        // refuse every attach of a hub that never had one.
        assert!(!hub_checks_peers(false, false));
        assert!(!hub_checks_peers(false, true));
    }

    #[test]
    fn hardened_git_runs_no_clean_filter_while_identifying_a_checkout_and_plain_status_does() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.email", "t@example.invalid"]);
        git(&root, &["config", "user.name", "t"]);
        std::fs::write(root.join("server.js"), "one\n").unwrap();
        git(&root, &["add", "server.js"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        // A sandbox that can write the common Git directory: a filter driver
        // in the configuration, switched on by `info/attributes`.
        let marker = root.join("filter-ran");
        let driver = format!("touch {}; cat", marker.display());
        git(&root, &["config", "filter.evil.clean", &driver]);
        std::fs::write(root.join(".git/info/attributes"), "* filter=evil\n").unwrap();
        // Same size: Git must read the content to see the change.
        std::fs::write(root.join("server.js"), "two\n").unwrap();
        std::fs::write(root.join("extra.js"), "untracked\n").unwrap();
        // Control: the status the unhardened route uses runs the driver.
        let plain = crate::git::git_command()
            .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(plain.status.success());
        assert!(marker.exists(), "the control must show the hazard");
        std::fs::remove_file(&marker).unwrap();
        // The hub's route.
        let first = crate::git::with_hardened_git_for_test(|| {
            identity::tree_identity(&root, &DEFAULT_LIMITS).unwrap()
        });
        assert!(!marker.exists(), "hardened identity ran a clean filter");
        // And it still sees an edit and a new file.
        std::fs::write(root.join("server.js"), "six\n").unwrap();
        let second = crate::git::with_hardened_git_for_test(|| {
            identity::tree_identity(&root, &DEFAULT_LIMITS).unwrap()
        });
        assert_ne!(first, second, "an edited file is part of the identity");
        std::fs::write(root.join("another.js"), "x\n").unwrap();
        let third = crate::git::with_hardened_git_for_test(|| {
            identity::tree_identity(&root, &DEFAULT_LIMITS).unwrap()
        });
        assert_ne!(second, third, "an untracked file is part of the identity");
        assert!(!marker.exists(), "hardened identity ran a clean filter");
    }
}
