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

/// The kernel's answers: `getpeereid`, `LOCAL_PEERTOKEN`/`LOCAL_PEERPID` and
/// `sandbox_check`.
#[derive(Debug, Clone, Copy)]
pub struct SystemPeers;

impl PeerInspector for SystemPeers {
    fn inspect(&self, stream: &UnixStream, hub_uid: u32) -> Result<(), &'static str> {
        let _span = crate::phase_telemetry::span("mcp_hub_peer_check");
        judge(
            hub_uid,
            super::hub::peer_uid(stream),
            peer_pid(stream),
            crate::sandbox_context::pid_sandboxed,
        )
    }
}

/// The peer verdict from what the kernel said. Fail closed at every step: a
/// peer that cannot be identified, a sandbox probe that is missing or
/// errors, are all refusals.
pub fn judge(
    hub_uid: u32,
    peer_uid: io::Result<u32>,
    peer_pid: io::Result<i32>,
    sandboxed: impl FnOnce(i32) -> Result<bool, &'static str>,
) -> Result<(), &'static str> {
    let uid = peer_uid.map_err(|_| "peer_unidentified")?;
    if uid != hub_uid {
        return Err("peer_uid_mismatch");
    }
    let pid = peer_pid.map_err(|_| "peer_unidentified")?;
    if pid <= 0 {
        return Err("peer_unidentified");
    }
    match sandboxed(pid)? {
        false => Ok(()),
        true => Err("peer_sandboxed"),
    }
}

/// The pid of the process that connected `stream`. The audit token
/// (`LOCAL_PEERTOKEN`, which also names the effective uid) is preferred; both
/// must agree with `getpeereid`'s uid when present.
#[cfg(target_os = "macos")]
fn peer_pid(stream: &UnixStream) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    /// `SOL_LOCAL`, `LOCAL_PEERPID` and `LOCAL_PEERTOKEN` of `<sys/un.h>`.
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERPID: libc::c_int = 0x002;
    const LOCAL_PEERTOKEN: libc::c_int = 0x006;
    let descriptor = stream.as_raw_fd();
    let mut token = [0u32; 8];
    let mut length = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: the descriptor is an open socket owned by `stream` for this
    // call; `token` and `length` are valid, writable and sized for an
    // `audit_token_t` (eight 32-bit values).
    let have_token = unsafe {
        libc::getsockopt(
            descriptor,
            SOL_LOCAL,
            LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    } == 0
        && length as usize == std::mem::size_of_val(&token);
    let mut pid: libc::pid_t = 0;
    let mut length = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: as above, for one `pid_t`.
    let have_pid = unsafe {
        libc::getsockopt(
            descriptor,
            SOL_LOCAL,
            LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut length,
        )
    } == 0;
    match (have_token, have_pid) {
        // `val[5]` of an audit token is the pid.
        (true, true) if i64::from(token[5]) != i64::from(pid) => {
            Err(io::Error::other("the peer's audit token and pid disagree"))
        }
        (true, _) => i32::try_from(token[5]).map_err(io::Error::other),
        (false, true) => Ok(pid),
        (false, false) => Err(io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "macos"))]
fn peer_pid(_stream: &UnixStream) -> io::Result<i32> {
    Err(io::Error::other("peer pids are read on macOS only"))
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

/// The hub's trust configuration: who may attach, and what a name means.
#[derive(Debug, Clone)]
pub struct TrustedAttach {
    pub peers: Arc<dyn PeerInspector>,
    pub resolver: Arc<dyn TrustedResolver>,
}

impl TrustedAttach {
    /// The launchd hub: kernel peer checks, and this host's configuration
    /// read with the hub's own environment.
    pub fn production() -> Self {
        Self {
            peers: Arc::new(SystemPeers),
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

/// The checkout root `candidate` names: canonical, and the top level of a
/// Git checkout.
fn checkout_root(candidate: &Path) -> Result<(PathBuf, config::RepositoryAnchor), Refusal> {
    let canonical = candidate.canonicalize().map_err(|error| {
        refuse(
            "invalid_repository",
            format!("{}: {error}", candidate.display()),
        )
    })?;
    match config::repository_anchor(&canonical) {
        Some((root, anchor)) if root == canonical => Ok((root, anchor)),
        _ => Err(refuse(
            "invalid_repository",
            format!(
                "{} is not the top level of a Git checkout",
                canonical.display()
            ),
        )),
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
        let repository = request
            .repo_root
            .as_deref()
            .map(checkout_root)
            .transpose()?;
        let trusted_digests = repository
            .as_ref()
            .map(|(_, anchor)| trust::trusted_digests(&mcp_dir, &anchor.identity))
            .unwrap_or_default();
        let cwd = repository
            .as_ref()
            .map(|(root, _)| root.clone())
            .or_else(|| self.variable("HOME").map(PathBuf::from))
            .unwrap_or_else(|| mcp_dir.clone());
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
        let caller = Caller {
            cwd,
            path_env: self.variable("PATH").cloned(),
            npm_cache: super::resolve::npm_cache_dir(
                self.variable("npm_config_cache").map(OsString::as_os_str),
                self.variable("HOME").map(OsString::as_os_str),
            ),
            from_worktree: request.from_worktree,
            env: self.environment.clone(),
            key_secret: mcp_secret,
            key_secret_error: None,
            identity_cache: Some(mcp_dir.join(identity::CACHE_DIRECTORY)),
            limits: DEFAULT_LIMITS,
        };
        let plan = key::plan(entry, &caller, &checkouts)
            .map_err(|failure| refuse(failure.code, failure.message))?;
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

    fn unsandboxed(_pid: i32) -> Result<bool, &'static str> {
        Ok(false)
    }

    #[test]
    fn a_peer_is_accepted_only_as_the_hubs_own_user_outside_any_sandbox() {
        assert_eq!(judge(HUB, Ok(HUB), Ok(4242), unsandboxed), Ok(()));
        assert_eq!(
            judge(HUB, Ok(HUB), Ok(4242), |_| Ok(true)),
            Err("peer_sandboxed")
        );
        assert_eq!(
            judge(HUB, Ok(502), Ok(4242), unsandboxed),
            Err("peer_uid_mismatch")
        );
        assert_eq!(
            judge(HUB, Ok(0), Ok(4242), unsandboxed),
            Err("peer_uid_mismatch"),
            "not even root"
        );
    }

    #[test]
    fn every_unknown_about_the_peer_refuses() {
        let broken_uid = || -> io::Result<u32> { Err(io::Error::other("no")) };
        let broken_pid = || -> io::Result<i32> { Err(io::Error::other("no")) };
        assert_eq!(
            judge(HUB, broken_uid(), Ok(4242), unsandboxed),
            Err("peer_unidentified")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), broken_pid(), unsandboxed),
            Err("peer_unidentified")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), Ok(0), unsandboxed),
            Err("peer_unidentified"),
            "pid 0 names nobody"
        );
        assert_eq!(
            judge(HUB, Ok(HUB), Ok(4242), |_| Err("sandbox_check_unavailable")),
            Err("sandbox_check_unavailable")
        );
        assert_eq!(
            judge(HUB, Ok(HUB), Ok(4242), |_| Err("sandbox_check_failed")),
            Err("sandbox_check_failed")
        );
        // The probe is not even asked about a peer of another user.
        assert_eq!(
            judge(HUB, Ok(502), Ok(4242), |_| panic!("asked")),
            Err("peer_uid_mismatch")
        );
    }

    #[test]
    fn the_real_probe_sees_a_unix_peer_in_this_process() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        // The peer of one end of a socket pair is this process.
        let uid = super::super::hub::peer_uid(&ours).unwrap();
        assert_eq!(uid, crate::service::transport::owner());
        drop(theirs);
        #[cfg(target_os = "macos")]
        {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let pid = peer_pid(&ours).unwrap();
            assert_eq!(pid as u32, std::process::id());
            // Whatever this runner's sandbox state, the probe answers (it
            // never errors for a live pid) and agrees with the self probe.
            let verdict = SystemPeers.inspect(&ours, crate::service::transport::owner());
            let sandboxed = crate::sandbox_context::pid_sandboxed(pid).unwrap();
            assert_eq!(verdict.is_err(), sandboxed, "{verdict:?}");
            // A peer that already hung up cannot be identified: refused.
            drop(theirs);
            assert_eq!(
                SystemPeers.inspect(&ours, crate::service::transport::owner()),
                Err("peer_unidentified")
            );
        }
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
}
