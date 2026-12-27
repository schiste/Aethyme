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

use super::checkouts::GitCheckouts;
use super::config::{self, HttpAuth, Scope, Sources, Transport};
use super::identity::{self, DEFAULT_LIMITS};
use super::key::{self, Caller};
use super::{secret, trust};
use crate::sandbox_context::AuditToken;
use serde_json::Value;
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod by_name;
mod checkout_safety;
mod host_resolver;
mod peer_policy;
mod peers;
mod refusal;
mod resolver;
mod trusted_attach;
mod trusted_paths;

pub use by_name::ByName;
use checkout_safety::{main_checkout, refuse_writable_path};
#[cfg(target_os = "macos")]
pub(crate) use peer_policy::peer_token;
#[cfg(not(target_os = "macos"))]
pub(crate) use peer_policy::peer_token;
pub use peer_policy::{hub_checks_peers, judge};
pub use peers::{PeerInspector, SystemPeers};
pub use refusal::Refusal;
use refusal::{FORBIDDEN_FIELDS, refuse};
use trusted_paths::{Kind, inside_any, private_to_owner, session_roots};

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
