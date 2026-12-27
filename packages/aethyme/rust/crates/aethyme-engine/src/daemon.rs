//! Engine-side daemon: serves read-only redb graph queries over a socket.
//!
//! Why this exists
//! ---------------
//! The daemon used to keep a resident `RepositoryMap` warm to avoid rebuilding
//! it for every `task-localize`, `symbol-batch`, and caller query. Those
//! surfaces now read `.aethyme/graph_store.redb` directly. The daemon remains
//! as stable socket/process plumbing for clients that want a long-lived engine
//! process, but it no longer constructs or owns the legacy in-memory map.
//!
//! Startup opens the redb store read-only and performs a tiny overview read so
//! missing or incompatible stores fail before the socket is advertised. Each
//! request opens a fresh read-only handle, preserving the same read/write
//! boundary as the CLI query commands.
//!
//! Wire protocol (JSON line-delimited over AF_UNIX)
//! ------------------------------------------------
//! Request:
//!   `{"command": "task-localize", "task": "<text>"}\n`
//!   `{"command": "ping"}\n`
//!   `{"command": "shutdown"}\n`
//!
//! Response:
//!   `{"ok": true, "result": <command-specific JSON>}\n`
//!   `{"ok": false, "error": "<message>"}\n`
//!
//! Each TCP-style accept handles exactly one request then closes. Stateless
//! from the client's perspective.
//!
//! Concurrency
//! -----------
//! Single-threaded request handler for v1. At typical agent rates (a few
//! req/s), serial dispatch is fine. Future thread-pool variants should keep
//! using read-only redb handles and avoid reintroducing map-backed query paths.
//!
//! Lifecycle
//! ---------
//! - Daemon binds on start after confirming the redb store is readable.
//! - Idle watcher exits the daemon after `idle_timeout` of inactivity.
//! - Explicit `shutdown` command terminates the loop and removes the socket.
//! - Store updates are explicit: rerun `aethyme-engine-cli index --repo <repo>`
//!   after fragment changes.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::graph::navigation::{
    callers_view_redb, task_anchors_view_redb, task_next_view_redb, task_scope_view_redb,
};
use crate::graph::search::symbol_search_redb;
use crate::model::task::TaskInput;
use crate::store::redb::graph_store::{GraphStore, OverviewV2Limits, ReadOnlyGraphStore};

mod bundle_binaries;
mod bundle_pair;
mod bundle_paths;
mod cleanup_names;
mod client;
mod config;
mod file_identity;
mod identity;
mod log_paths;
mod managed_install;
mod pid_paths;
mod pin_accessors;
mod pin_acquire;
mod pin_executable;
mod pin_file;
mod pin_file_checks;
mod pin_handoff;
mod reply;
mod request;
mod socket_paths;
mod spawn;
mod update_lock;
mod update_lock_file;
mod validation_budget;
mod version_probe;
use bundle_pair::managed_root_identity;
pub use bundle_pair::validate_runtime_bundle_pair;
use cleanup_names::{validate_bundle_name, validate_cleanup_component, validate_managed_root};
pub use client::send_request;
use file_identity::{
    runtime_binary_digest, runtime_directory_identity, runtime_executable_identity,
};
pub use identity::{runtime_build_identity, version_banner_matches};
pub use log_paths::{logfile_path_for, logfile_path_for_identity};
use managed_install::{
    is_private_directory_metadata, managed_bundle_location, path_is_managed_install,
};
pub use pid_paths::{pidfile_path_for, pidfile_path_for_identity};
#[cfg(test)]
use pin_file::open_runtime_pin_file_checked;
use pin_file::{open_runtime_pin_file, try_exclusive_runtime_pin};
use pin_file_checks::{
    set_close_on_exec, validate_open_runtime_pin_file, validate_open_runtime_pin_file_checked,
};
#[cfg(test)]
use pin_handoff::take_inherited_pin_file_from_stdin;
use reply::{daemon_ping_payload, send_error, send_ok_raw, send_ok_value};
use request::{batch_keys, open_daemon_store, repo_from_state, symbol_limit};
#[cfg(test)]
use socket_paths::socket_path_in_dir;
pub use socket_paths::{socket_path_for, socket_path_for_identity};
#[cfg(test)]
use spawn::clear_runtime_pin_handoff_environment;
pub use spawn::start_detached_with_runtime_pin;
use update_lock_file::{acquire_shared_update_lock, validate_update_lock_file};
#[cfg(test)]
use version_probe::bounded_version_output;
use version_probe::probe_version_banner;

mod serve;
pub use serve::serve_forever;

/// Filename prefix for daemon sockets. Originally a disambiguator: the
/// retired Python daemon (`src/daemon.py`, removed 2026-07-13) shared
/// this `$TMPDIR/aethyme` namespace with its own `aethyme.sock`. The prefix
/// remains stable; the key also includes the full runtime build identity so
/// clients do not attach to a daemon from another build.
const SOCKET_PREFIX: &str = "engine-";
const SOCKET_DIR_NAME: &str = "aethyme";
/// Version of the line-delimited JSON request/response contract.
pub const ENGINE_PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_IDLE_TIMEOUT_SECONDS: u64 = 1800; // 30 min
const RUNTIME_PIN_DIRECTORY: &str = "runtime-pins";
const RUNTIME_UPDATE_LOCK_FILENAME: &str = ".update.lock";
const RUNTIME_PIN_STDIN_ENV: &str = "AETHYME_ENGINE_RUNTIME_PIN_STDIN";
const RUNTIME_PIN_PATH_ENV: &str = "AETHYME_ENGINE_RUNTIME_PIN_PATH";
const VERSION_PROBE_BYTES: usize = 4096;
const VERSION_PROBE_BUDGET: Duration = Duration::from_secs(2);
const MAX_RUNTIME_BINARY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_RUNTIME_VALIDATION_TIME: Duration = Duration::from_secs(12);
const MAX_RUNTIME_VALIDATION_BYTES: u64 = 512 * 1024 * 1024;

/// Runtime coordination belongs beside the daemon because both updater
/// cleanup and engine startup use the same lock order and pin transfer. The
/// broker owns receipt discovery and bounded candidate selection.
///
/// Shared runtime pin for one immutable installer bundle. The open file's
/// shared flock is released by closing the last descriptor, so a caller may
/// deliberately pass this descriptor to the daemon child.
#[derive(Debug)]
pub struct RuntimeBundlePin {
    file: File,
    path: PathBuf,
    managed_root: PathBuf,
    bundle_name: String,
}

#[derive(Debug)]
pub enum RuntimeBundlePinAttempt {
    Missing,
    Busy,
    Acquired(RuntimeBundlePin),
}

/// Shared or exclusive claim on an installation's persistent update lock.
/// Acquire this before a bundle pin: the updater takes the exclusive update
/// lock before checking bundle pins, so the order is always update then pin.
#[derive(Debug)]
pub struct RuntimeUpdateLock {
    _file: File,
}

/// Time and aggregate hashing budget shared by a bounded version-pair scan.
pub struct RuntimeValidationBudget {
    deadline: Instant,
    remaining_binary_bytes: u64,
}

/// Validated paths from one immutable versioned router/engine pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeBundlePaths {
    managed_root: PathBuf,
    bundle_name: String,
    directory: PathBuf,
    router_path: PathBuf,
    engine_path: PathBuf,
    router_sha256: String,
    engine_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeFileIdentity {
    device: u64,
    inode: u64,
    links: u64,
    length: u64,
    mode: u32,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeDirectoryIdentity {
    device: u64,
    inode: u64,
    uid: u32,
    mode: u32,
}

struct VersionOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
}

struct VersionProbeChild {
    child: std::process::Child,
    reaped: bool,
}

/// Options for [`start_detached_with_runtime_pin`].
#[derive(Default)]
pub struct StartOptions {
    pub idle_timeout: Option<String>,
}

/// Outcome of [`start_detached_with_runtime_pin`].
pub enum StartOutcome {
    /// A live daemon already owns the pidfile.
    AlreadyRunning(i32),
    /// A new server process was spawned (detached, own session). The
    /// caller receives the [`std::process::Child`] handle: a spawned
    /// server that dies on startup becomes a zombie of the *caller*
    /// until reaped, so liveness must be checked with `try_wait()` on
    /// this handle — a `kill(pid, 0)` probe reports zombies as alive.
    Spawned(std::process::Child),
}

/// Server state held across requests.
struct DaemonState {
    repo: PathBuf,
    last_activity: Instant,
}

/// Configurable parameters for daemon lifecycle.
pub struct DaemonConfig {
    pub repo: PathBuf,
    pub idle_timeout: Duration,
}

/// Handle one request. Returns `true` if the request was a shutdown command.
fn handle_request(mut stream: UnixStream, state: &Arc<Mutex<DaemonState>>) -> bool {
    // Bound the client's request size so a misbehaving client can't pin us.
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.contains(&b'\n') || buf.len() > 64 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return false;
    }

    let line = String::from_utf8_lossy(&buf).into_owned();
    let line = line.split('\n').next().unwrap_or("").trim();

    let request: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            send_error(&mut stream, &format!("invalid JSON request: {e}"));
            return false;
        }
    };

    let command = request
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    {
        let mut s = state.lock().expect("daemon state lock poisoned");
        s.last_activity = Instant::now();
    }

    match command {
        "identity" => {
            send_ok_value(
                &mut stream,
                serde_json::json!({
                    "ok": true,
                    "protocol_version": ENGINE_PROTOCOL_VERSION,
                    "build_identity": runtime_build_identity(),
                }),
            );
            false
        }
        "ping" => {
            let repo = repo_from_state(state);
            match open_daemon_store(&repo).and_then(|store| daemon_ping_payload(&repo, &store)) {
                Ok(payload) => send_ok_value(&mut stream, payload),
                Err(e) => send_error(&mut stream, &e),
            }
            false
        }
        "shutdown" => {
            send_ok_value(&mut stream, serde_json::json!({"ok": true}));
            true
        }
        "task-localize" => {
            let task_text = request.get("task").and_then(|v| v.as_str()).unwrap_or("");
            let repo = repo_from_state(state);
            let task = TaskInput::from_task_text(task_text);
            match open_daemon_store(&repo).and_then(|store| {
                let anchors = task_anchors_view_redb(&store, &task).map_err(|e| e.to_string())?;
                let scope = task_scope_view_redb(&store, &task).map_err(|e| e.to_string())?;
                let next = task_next_view_redb(&store, &task).map_err(|e| e.to_string())?;
                Ok(crate::json::task_localization_view(&anchors, &scope, &next))
            }) {
                Ok(view) => send_ok_raw(&mut stream, &view),
                Err(e) => send_error(&mut stream, &e),
            }
            false
        }
        "symbol-batch" => {
            // Run the redb-backed V2 matcher for each query.
            // Returns a JSON object keyed by query: {query → [SearchHit, ...]}.
            // Mirrors the `aethyme-engine-cli symbol-batch` shape so a client
            // can route through the daemon or the CLI interchangeably.
            let queries = match batch_keys(&request, "queries") {
                Ok(keys) => keys,
                Err(error) => {
                    send_error(&mut stream, &error);
                    return false;
                }
            };
            let limit = match symbol_limit(&request) {
                Ok(limit) => limit,
                Err(error) => {
                    send_error(&mut stream, error);
                    return false;
                }
            };
            let repo = repo_from_state(state);
            match open_daemon_store(&repo).and_then(|store| {
                let mut results: serde_json::Map<String, serde_json::Value> =
                    serde_json::Map::new();
                for query in queries {
                    let hits =
                        symbol_search_redb(&store, query, limit).map_err(|e| e.to_string())?;
                    let arr: Vec<serde_json::Value> = hits
                        .into_iter()
                        .map(|h| {
                            serde_json::json!({
                                "id": h.id,
                                "name": h.name,
                                "kind": h.kind,
                                "file": h.file,
                                "line": h.line,
                                "score": h.score,
                                "reason": h.reason,
                            })
                        })
                        .collect();
                    results.insert(query.to_owned(), serde_json::Value::Array(arr));
                }
                Ok(serde_json::json!({
                    "ok": true,
                    "result": serde_json::Value::Object(results),
                }))
            }) {
                Ok(payload) => send_ok_value(&mut stream, payload),
                Err(e) => send_error(&mut stream, &e),
            }
            false
        }
        "callers-of" => {
            // Look up callers through redb relation views. Returns map keyed by symbol id:
            // `{symbol_id → [{ "id": ..., "label": ..., "path": ... },
            // ...]}`. Symbols not found in the graph store map to empty
            // arrays (not errors — common when a symbol-search hit
            // came from a file with no callgraph edges yet).
            let targets = match batch_keys(&request, "targets") {
                Ok(keys) => keys,
                Err(error) => {
                    send_error(&mut stream, &error);
                    return false;
                }
            };
            let repo = repo_from_state(state);
            match open_daemon_store(&repo).and_then(|store| {
                let mut results: serde_json::Map<String, serde_json::Value> =
                    serde_json::Map::new();
                for target in targets {
                    let view = callers_view_redb(&store, target).map_err(|e| e.to_string())?;
                    let arr: Vec<serde_json::Value> = view
                        .items
                        .into_iter()
                        .map(|item| {
                            serde_json::json!({
                                "id": item.id,
                                "kind": item.kind,
                                "display": item.display,
                                "relation": item.relation,
                                "confidence": item.confidence,
                            })
                        })
                        .collect();
                    results.insert(target.to_owned(), serde_json::Value::Array(arr));
                }
                Ok(serde_json::json!({
                    "ok": true,
                    "result": serde_json::Value::Object(results),
                }))
            }) {
                Ok(payload) => send_ok_value(&mut stream, payload),
                Err(e) => send_error(&mut stream, &e),
            }
            false
        }
        other => {
            send_error(&mut stream, &format!("unknown command: {other:?}"));
            false
        }
    }
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    error: &'a str,
}

#[cfg(test)]
mod pin_tests;
#[cfg(test)]
mod server_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_keys_validate_all_entries_before_search_and_deduplicate() {
        use serde_json::json;
        for field in ["queries", "targets"] {
            let request = json!({ (field): ["b", "a", "b"] });
            assert_eq!(batch_keys(&request, field).unwrap(), ["b", "a"]);
            for invalid in [
                json!({}),
                json!({(field): []}),
                json!({(field): "key"}),
                json!({(field): ["a", 42]}),
            ] {
                assert!(batch_keys(&invalid, field).is_err());
            }
        }
        assert_eq!(symbol_limit(&json!({})), Ok(20));
        assert_eq!(symbol_limit(&json!({"limit": 0})), Ok(0));
        for limit in [json!(-1), json!(2.5), json!(null), json!("5")] {
            assert!(symbol_limit(&json!({"limit": limit})).is_err());
        }
    }

    fn canonical_fixture_root(temp: &tempfile::TempDir) -> PathBuf {
        fs::canonicalize(temp.path()).expect("temporary fixture root should resolve")
    }

    #[test]
    fn socket_path_is_in_aethyme_namespace() {
        let path = socket_path_for(Path::new("/some/repo/path"));
        let parent = path.parent().expect("socket has a parent");
        assert_eq!(
            parent.file_name().and_then(|n| n.to_str()),
            Some(SOCKET_DIR_NAME)
        );
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(SOCKET_PREFIX));
        assert!(name.ends_with(".sock"));
    }

    #[test]
    fn socket_path_is_stable_for_same_repo() {
        let a = socket_path_for(Path::new("/some/repo"));
        let b = socket_path_for(Path::new("/some/repo"));
        assert_eq!(a, b);
    }

    #[test]
    fn socket_path_differs_per_repo() {
        let a = socket_path_for(Path::new("/some/repo"));
        let b = socket_path_for(Path::new("/some/other-repo"));
        assert_ne!(a, b);
    }

    #[test]
    fn socket_path_can_use_explicit_socket_dir() {
        let dir = Path::new("/tmp/aethyme-codex-engine-sockets");
        let path = socket_path_in_dir(Path::new("/some/repo"), dir, "test-build");
        assert_eq!(path.parent(), Some(dir));
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(SOCKET_PREFIX));
        assert!(name.ends_with(".sock"));
    }

    #[test]
    fn daemon_endpoints_are_keyed_by_full_build_identity() {
        let repo = Path::new("/some/repo");
        let first = "0.8.51 (build_revision=first build_commit=aaaa)";
        let second = "0.8.51 (build_revision=second build_commit=bbbb)";
        assert_ne!(
            socket_path_for_identity(repo, first),
            socket_path_for_identity(repo, second)
        );
        assert_ne!(
            pidfile_path_for_identity(repo, first),
            pidfile_path_for_identity(repo, second)
        );
        assert!(pidfile_path_for_identity(repo, first).starts_with(repo.join(".aethyme")));
        assert_eq!(
            logfile_path_for_identity(repo, first),
            Path::new("/some/repo/.aethyme/engine-daemon.log")
        );
    }

    #[test]
    fn version_banner_requires_program_and_full_identity_but_ignores_build_date() {
        let identity = "0.8.51 (build_revision=abc build_commit=def)";
        assert!(version_banner_matches(
            "aethyme 0.8.51 (build_revision=abc build_commit=def) build_date=2026-10-31",
            "aethyme",
            identity
        ));
        assert!(!version_banner_matches(
            "aethyme 0.8.51 (build_revision=abc build_commit=xyz)",
            "aethyme",
            identity
        ));
        assert!(!version_banner_matches(
            "aethyme-engine-cli 0.8.51 (build_revision=abc build_commit=def)",
            "aethyme",
            identity
        ));
    }

    #[test]
    fn daemon_start_clears_caller_pin_markers_before_launch_mode_selection() {
        let mut command = Command::new("aethyme-engine-cli");
        command
            .env(RUNTIME_PIN_STDIN_ENV, "1")
            .env(RUNTIME_PIN_PATH_ENV, "/tmp/untrusted-runtime-pin");

        clear_runtime_pin_handoff_environment(&mut command);

        for name in [RUNTIME_PIN_STDIN_ENV, RUNTIME_PIN_PATH_ENV] {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| { key == std::ffi::OsStr::new(name) && value.is_none() })
            );
        }
    }

    #[test]
    fn daemon_pin_lifetime_is_close_only() {
        let repository = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&repository);
        let managed_root = fixture_root.join(".aethyme-managed");
        std::fs::create_dir(&managed_root).unwrap();
        let pin = RuntimeBundlePin::acquire_shared(&managed_root, "v0.8.51-0123456789ab").unwrap();
        let child_copy = pin.file().try_clone().unwrap();
        drop(pin);

        let exclusive =
            RuntimeBundlePin::try_acquire_exclusive(&managed_root, "v0.8.51-0123456789ab").unwrap();
        assert!(matches!(exclusive, RuntimeBundlePinAttempt::Busy));
        drop(child_copy);
        assert!(matches!(
            RuntimeBundlePin::try_acquire_exclusive(&managed_root, "v0.8.51-0123456789ab").unwrap(),
            RuntimeBundlePinAttempt::Acquired(_)
        ));
    }

    #[test]
    fn cleanup_pin_does_not_relax_live_or_inherited_runtime_names() {
        let temp = tempfile::tempdir().unwrap();
        let root = canonical_fixture_root(&temp).join(".aethyme-managed");
        fs::create_dir(&root).unwrap();
        for name in ["orphan", ".staging-old"] {
            assert!(RuntimeBundlePin::acquire_shared(&root, name).is_err());
            assert!(RuntimeBundlePin::try_acquire_exclusive(&root, name).is_err());
            let pin = open_runtime_pin_file_checked(&root, name, true, validate_cleanup_component)
                .unwrap();
            pin.file.lock_shared().unwrap();
            assert!(
                validate_open_runtime_pin_file(pin.file.try_clone().unwrap(), pin.pin_path())
                    .is_err()
            );
            assert!(matches!(
                RuntimeBundlePin::try_acquire_exclusive_for_cleanup(&root, name).unwrap(),
                Some(RuntimeBundlePinAttempt::Busy)
            ));
            drop(pin);
            assert!(matches!(
                RuntimeBundlePin::try_acquire_exclusive_for_cleanup(&root, name).unwrap(),
                Some(RuntimeBundlePinAttempt::Acquired(_))
            ));
        }
    }

    #[test]
    fn cleanup_pin_distinguishes_unknown_names_from_malformed_pins() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = canonical_fixture_root(&temp).join(".aethyme-managed");
        fs::create_dir(&root).unwrap();
        for name in ["", ".", "..", "../escape", "a/b", "unknown name"] {
            assert!(
                RuntimeBundlePin::try_acquire_exclusive_for_cleanup(&root, name)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(!root.join(RUNTIME_PIN_DIRECTORY).exists());
        let pin = open_runtime_pin_file_checked(&root, "orphan", true, validate_cleanup_component)
            .unwrap();
        let path = pin.pin_path().to_path_buf();
        drop(pin);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(RuntimeBundlePin::try_acquire_exclusive_for_cleanup(&root, "orphan").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn runtime_pin_rejects_a_symlinked_parent_alias() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&temp);
        let managed_root = fixture_root.join(".aethyme-managed");
        fs::create_dir(&managed_root).unwrap();
        let alias_parent = fixture_root.join("alias-parent");
        symlink(&fixture_root, &alias_parent).unwrap();

        let error = RuntimeBundlePin::acquire_shared(
            &alias_parent.join(".aethyme-managed"),
            "v0.8.51-0123456789ab",
        )
        .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("managed runtime root is not a private real directory")
        );
        assert!(!managed_root.join(RUNTIME_PIN_DIRECTORY).exists());
    }

    #[test]
    fn shared_update_lock_excludes_exclusive_updater_and_releases_on_drop() {
        let repository = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&repository);
        let managed_root = fixture_root.join(".aethyme-managed");
        std::fs::create_dir(&managed_root).unwrap();

        let shared = RuntimeUpdateLock::try_shared(&managed_root)
            .unwrap()
            .unwrap();
        assert!(
            RuntimeUpdateLock::try_exclusive(&managed_root)
                .unwrap()
                .is_none()
        );
        drop(shared);

        let exclusive = RuntimeUpdateLock::try_exclusive(&managed_root)
            .unwrap()
            .unwrap();
        assert!(
            RuntimeUpdateLock::try_shared(&managed_root)
                .unwrap()
                .is_none()
        );
        drop(exclusive);
        assert!(
            RuntimeUpdateLock::try_shared(&managed_root)
                .unwrap()
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn runtime_pair_validation_requires_both_binaries_to_match_full_identity() {
        use std::os::unix::fs::PermissionsExt;

        fn write_version_script(path: &Path, banner: &str) {
            fs::write(path, format!("#!/bin/sh\nprintf '%s\\n' \"{banner}\"\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let temp = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&temp);
        let managed_root = fixture_root.join(".aethyme-managed");
        std::fs::create_dir(&managed_root).unwrap();
        let versions = managed_root.join("versions");
        std::fs::create_dir(&versions).unwrap();
        let bundle_name = format!("v{}-0123456789ab", env!("CARGO_PKG_VERSION"));
        let bundle = versions.join(&bundle_name);
        std::fs::create_dir(&bundle).unwrap();
        let identity = runtime_build_identity();
        write_version_script(
            &bundle.join("aethyme"),
            &format!("aethyme {identity} build_date=test"),
        );
        write_version_script(
            &bundle.join("aethyme-engine-cli"),
            &format!("aethyme-engine-cli {identity} build_date=test"),
        );

        let mut budget = RuntimeValidationBudget::new(Duration::from_secs(5), 1024 * 1024);
        let pair =
            validate_runtime_bundle_pair(&managed_root, &bundle_name, &identity, &mut budget)
                .unwrap()
                .unwrap();
        assert_eq!(pair.bundle_name(), bundle_name);
        assert_eq!(pair.engine_path(), bundle.join("aethyme-engine-cli"));
        assert_eq!(pair.router_sha256().len(), 64);
        assert_eq!(pair.engine_sha256().len(), 64);

        let mut mismatch_budget = RuntimeValidationBudget::new(Duration::from_secs(5), 1024 * 1024);
        assert!(
            validate_runtime_bundle_pair(
                &managed_root,
                &bundle_name,
                "0.8.51 (build_revision=wrong build_commit=wrong)",
                &mut mismatch_budget,
            )
            .unwrap()
            .is_none()
        );
    }

    #[cfg(unix)]
    fn write_test_runtime_binary(path: &Path, program: &str, identity: &str) {
        use std::os::unix::fs::PermissionsExt;

        let banner = format!("{program} {identity} build_date=test");
        fs::write(path, format!("#!/bin/sh\nprintf '%s\\n' \"{banner}\"\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn direct_managed_engine_start_pins_the_exact_matching_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&temp);
        let managed_root = fixture_root.join(".aethyme-managed");
        let bundle_name = format!("v{}-0123456789ab", env!("CARGO_PKG_VERSION"));
        let bundle = managed_root.join("versions").join(&bundle_name);
        fs::create_dir_all(&bundle).unwrap();
        let identity = runtime_build_identity();
        write_test_runtime_binary(&bundle.join("aethyme"), "aethyme", &identity);
        let engine_path = bundle.join("aethyme-engine-cli");
        write_test_runtime_binary(&engine_path, "aethyme-engine-cli", &identity);

        let pin = RuntimeBundlePin::for_executable(&engine_path, &identity)
            .unwrap()
            .expect("managed executable should be pinned");

        assert_eq!(pin.bundle_name(), bundle_name);
        assert_eq!(pin.engine_path(), engine_path);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_version_output_accepts_stdout_eof_before_child_exit() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("slow-after-close");
        fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s\\n' 'aethyme fixture'\nexec 1>&-\nsleep 0.1\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();

        let output = bounded_version_output(&executable, Duration::from_secs(1)).unwrap();

        assert!(output.status.success());
        assert_eq!(output.stdout, b"aethyme fixture\n");
    }

    #[cfg(unix)]
    #[test]
    fn direct_unmanaged_engine_start_keeps_the_unmanaged_path() {
        let temp = tempfile::tempdir().unwrap();
        let engine_path = temp.path().join("aethyme-engine-cli");
        write_test_runtime_binary(
            &engine_path,
            "aethyme-engine-cli",
            &runtime_build_identity(),
        );

        assert!(
            RuntimeBundlePin::for_executable(&engine_path, &runtime_build_identity())
                .unwrap()
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn direct_managed_engine_start_fails_closed_for_a_broken_public_selector() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&temp);
        let install_dir = fixture_root.join("bin");
        fs::create_dir_all(install_dir.join(".aethyme-managed")).unwrap();
        let engine_path = install_dir.join("aethyme-engine-cli");
        symlink(
            Path::new(".aethyme-managed/current/aethyme-engine-cli"),
            &engine_path,
        )
        .unwrap();

        let error =
            RuntimeBundlePin::for_executable(&engine_path, &runtime_build_identity()).unwrap_err();

        assert!(error.contains("resolve managed engine executable"));
    }

    #[test]
    fn inherited_pin_child_keeps_bundle_busy_after_parent_drops_its_copy() {
        const READY_ENV: &str = "AETHYME_TEST_RUNTIME_PIN_READY";
        const RELEASE_ENV: &str = "AETHYME_TEST_RUNTIME_PIN_RELEASE";
        const CHILD_TEST: &str =
            "inherited_pin_child_keeps_bundle_busy_after_parent_drops_its_copy";

        if let Some(ready_path) = std::env::var_os(READY_ENV) {
            let _pin = take_inherited_pin_file_from_stdin()
                .unwrap()
                .expect("child stdin holds inherited pin");
            let ready_path = PathBuf::from(ready_path);
            let release_path = PathBuf::from(std::env::var_os(RELEASE_ENV).unwrap());
            fs::write(&ready_path, b"ready").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !release_path.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                release_path.exists(),
                "parent did not release child pin test"
            );
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let fixture_root = canonical_fixture_root(&temp);
        let managed_root = fixture_root.join(".aethyme-managed");
        fs::create_dir(&managed_root).unwrap();
        let bundle_name = "v0.8.51-0123456789ab";
        let pin = RuntimeBundlePin::acquire_shared(&managed_root, bundle_name).unwrap();
        let ready_path = fixture_root.join("child-ready");
        let release_path = fixture_root.join("child-release");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--nocapture")
            .arg(CHILD_TEST)
            .stdin(Stdio::from(pin.file().try_clone().unwrap()))
            .env(RUNTIME_PIN_STDIN_ENV, "1")
            .env(RUNTIME_PIN_PATH_ENV, pin.pin_path())
            .env(READY_ENV, &ready_path)
            .env(RELEASE_ENV, &release_path)
            .spawn()
            .unwrap();
        drop(pin);

        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready_path.exists(), "child did not take the inherited pin");
        assert!(matches!(
            RuntimeBundlePin::try_acquire_exclusive(&managed_root, bundle_name).unwrap(),
            RuntimeBundlePinAttempt::Busy
        ));

        fs::write(&release_path, b"release").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(matches!(
            RuntimeBundlePin::try_acquire_exclusive(&managed_root, bundle_name).unwrap(),
            RuntimeBundlePinAttempt::Acquired(_)
        ));
    }
}
