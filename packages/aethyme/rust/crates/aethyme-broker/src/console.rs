//! One console per repository, or one per worktree.
//!
//! Agent isolation and operator singularity are different problems that want
//! opposite defaults, and conflating them is what produces two local URLs that
//! both answer while serving different revisions. An agent needs its own
//! worktree so two sessions cannot corrupt each other's tree. An operator needs
//! exactly one console, because a browser tab carries no evidence of which
//! checkout is behind it and an HTTP 200 is not proof that the intended code is
//! running.
//!
//! Which default is right depends on the repository, not on the broker. A light
//! dev server wants one console for the whole repository; an expensive one wants
//! a console per worktree sharing the heavy backing services. Those are not two
//! architectures -- they are the same four host resource kinds composed
//! differently:
//!
//! | mode           | reserves                                             |
//! |----------------|------------------------------------------------------|
//! | `singular`     | an exclusive key, and one fixed port                  |
//! | `per_worktree` | a port from a range, a private namespace, a pool slot |
//! | `unmanaged`    | nothing                                               |
//!
//! `unmanaged` remains an explicit opt-out. `--allow-parallel` is a narrower
//! escape hatch for tests: it keeps the console in the broker registry and
//! takes another port, while deliberately bypassing only the repository-wide
//! singleton key.

use crate::git::{GitError, GitRepo};
use crate::resources::{
    HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HostResourceGrant, HostResourceKind, HostResourceLease,
    HostResourceRequest, HostResourceRequirement,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod config;
mod health;
mod holder;
mod leases;
mod marker;
mod marker_read;
mod marker_write;
mod names;
mod request;
mod revision;
mod status_names;

pub use health::classify_console;
pub use health::console_health;
pub use holder::console_holder_identity;
pub use holder::console_holder_replaced;
pub use leases::console_leases;
pub use leases::console_port;
pub use marker_read::console_marker_for_lease;
pub use marker_read::read_console_markers;
pub use marker_read::remove_console_marker;
pub use marker_write::console_marker_directory;
use marker_write::marker_directory;
pub use marker_write::write_console_marker;
pub use request::console_identity;
pub use request::console_request;
pub use request::console_request_with_options;
pub use revision::console_revision;
use revision::short_fingerprint;
pub use revision::worktree_fingerprint;

/// The local runtime contract between `console run` and the server it starts.
pub const CONSOLE_MARKER_SCHEMA_VERSION: u32 = 1;

pub const CONSOLE_MARKER_ENV: &str = "AETHYME_CONSOLE_MARKER";

pub const CONSOLE_MARKER_DIGEST_ENV: &str = "AETHYME_CONSOLE_MARKER_DIGEST";

pub const CONSOLE_INTEGRATION_REF: &str = "aethyme/integration";

const CONSOLE_MARKER_DIRECTORY: &str = "console-markers";

/// Port for `singular`, and the base of the range for `per_worktree`.
pub const DEFAULT_CONSOLE_PORT: u16 = 4173;

/// Top of the default `per_worktree` range: 27 concurrent worktrees is far more
/// than a human operates, and a bounded range keeps the allocation legible.
pub const DEFAULT_CONSOLE_PORT_END: u16 = 4199;

/// Concurrent `per_worktree` consoles before the pool refuses. The limit exists
/// so an abandoned fleet cannot quietly exhaust the machine.
pub const DEFAULT_CONSOLE_POOL_LIMIT: u32 = 4;

/// Lease lifetime. A supervised console renews while it runs, so this only
/// bounds how long a crashed holder's reservation survives.
pub const DEFAULT_CONSOLE_TTL_SECONDS: u64 = 900;

/// Resource keys. These become `AETHYME_RESOURCE_PORT`, `_NAMESPACE`, `_SLOT`
/// and `_CONSOLE` in the served process, which is the contract a dev server
/// reads to report what it is serving.
pub const CONSOLE_PORT_KEY: &str = "port";

pub const CONSOLE_NAMESPACE_KEY: &str = "namespace";

pub const CONSOLE_SLOT_KEY: &str = "slot";

pub const CONSOLE_EXCLUSIVE_KEY: &str = "console";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleIntegrationRelation {
    Current,
    Behind,
    Ahead,
    Diverged,
    Unavailable,
}

/// Exact source revision observed when a console starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleRevision {
    pub branch: String,
    pub commit: String,
    pub dirty: bool,
    pub integration_branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_head: Option<String>,
    pub integration_relation: ConsoleIntegrationRelation,
    pub ahead_commits: u64,
    pub behind_commits: u64,
}

/// The repository/checkout identity shown before a revision is attached.
///
/// The path-only constructor remains useful to callers that only have paths;
/// the CLI uses [`ConsoleIdentity::with_revision`] so its status answer always
/// includes the exact Git observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsoleIdentity {
    pub repository: String,
    pub mode: ConsoleMode,
    pub worktree_fingerprint: String,
    /// True when the console is served from the primary checkout. A console
    /// served from an agent worktree is legitimate but not canonical, and
    /// saying so is the difference between a URL and a trustworthy URL.
    pub canonical: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_relation: Option<ConsoleIntegrationRelation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead_commits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind_commits: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleMode {
    Singular,
    PerWorktree,
    Unmanaged,
}

/// `[console]` section of `.aethyme/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleConfig {
    pub mode: ConsoleMode,
    pub port_start: u16,
    pub port_end: u16,
    pub pool_limit: u32,
    pub ttl_seconds: u64,
}

/// Content-addressed runtime identity published for the process serving a
/// loopback console. The marker is local host state, not repository state, so
/// it can include the resolved worktree path without dirtying the checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleRuntimeMarker {
    pub schema_version: u32,
    pub marker_digest: String,
    pub request_id: String,
    pub lease_id: String,
    pub repository: String,
    pub branch: String,
    pub commit: String,
    pub dirty: bool,
    pub worktree: String,
    pub worktree_fingerprint: String,
    pub port: u16,
    pub mode: ConsoleMode,
    pub canonical: bool,
    pub parallel: bool,
    pub integration_branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_head: Option<String>,
    pub integration_relation: ConsoleIntegrationRelation,
    pub ahead_commits: u64,
    pub behind_commits: u64,
}

#[derive(Debug, Serialize)]
struct ConsoleMarkerDigestInput<'a> {
    schema_version: u32,
    request_id: &'a str,
    lease_id: &'a str,
    repository: &'a str,
    branch: &'a str,
    commit: &'a str,
    dirty: bool,
    worktree: &'a str,
    worktree_fingerprint: &'a str,
    port: u16,
    mode: ConsoleMode,
    canonical: bool,
    parallel: bool,
    integration_branch: &'a str,
    integration_head: &'a Option<String>,
    integration_relation: ConsoleIntegrationRelation,
    ahead_commits: u64,
    behind_commits: u64,
}

/// A verified marker and its host-state path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleMarkerRecord {
    pub path: PathBuf,
    pub marker: ConsoleRuntimeMarker,
}

/// Whether the checkout a console's marker recorded still exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleCheckoutStatus {
    Present,
    Missing,
    /// No verified marker, so the served path is not known.
    Unknown,
}

/// Why a console no longer serves what its inventory row claims (#374).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleStaleReason {
    /// The recorded worktree was removed while the server kept running.
    WorktreeMissing,
    /// The supervising `console run` process is gone.
    HolderGone,
    /// Nobody renewed the lease within its TTL.
    LeaseExpired,
}

/// Lifecycle evidence for one console lease, independent of worktree cleanup:
/// a removed worktree does not stop the process serving it, so the process
/// has to be visible on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsoleHealth {
    pub checkout: ConsoleCheckoutStatus,
    /// `None` when the lease recorded no holder.
    pub holder_alive: Option<bool>,
    pub stale_reasons: Vec<ConsoleStaleReason>,
}

/// Whether the live process at a lease's `holder_pid` is provably the
/// process the lease was granted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleHolderIdentity {
    /// It started no later than the lease was granted.
    Proven,
    /// It started after the lease was granted: the pid was reused, and
    /// signalling it would hit an unrelated process.
    Replaced,
    /// No holder was recorded, or this platform cannot report a wall-clock
    /// start time for it. Not evidence of reuse, but not proof against it.
    Unproven,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{HostLeaseState, HostResourceAllocation, HostResourceLease};

    fn write_config(root: &Path, body: &str) {
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(root.join(".aethyme/config.toml"), body).unwrap();
    }

    fn requirement<'a>(
        request: &'a HostResourceRequest,
        key: &str,
    ) -> Option<&'a HostResourceRequirement> {
        request.resources.iter().find(|r| r.key == key)
    }

    #[test]
    fn a_repository_with_no_console_section_is_singular() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(ConsoleConfig::load(dir.path()), ConsoleConfig::default());
        assert_eq!(ConsoleConfig::default().mode, ConsoleMode::Singular);
    }

    /// An unrelated `[promote]` section must not be read as console policy.
    #[test]
    fn an_unrelated_section_leaves_the_default_intact() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "[promote]\nmode = 'manual'\n");
        assert_eq!(ConsoleConfig::load(dir.path()).mode, ConsoleMode::Singular);
    }

    #[test]
    fn the_console_section_is_read() {
        let dir = tempfile::tempdir().unwrap();
        write_config(
            dir.path(),
            "[console]\nmode = 'per_worktree'\nport = 5000\nport_end = 5010\npool_limit = 7\nttl_seconds = 60\n",
        );
        let config = ConsoleConfig::load(dir.path());
        assert_eq!(config.mode, ConsoleMode::PerWorktree);
        assert_eq!(config.port_start, 5000);
        assert_eq!(config.port_end, 5010);
        assert_eq!(config.pool_limit, 7);
        assert_eq!(config.ttl_seconds, 60);
    }

    /// The CLI spells it `per-worktree` and TOML spells it `per_worktree`;
    /// copying one into the other must not silently select a different mode.
    #[test]
    fn both_spellings_of_per_worktree_parse() {
        assert_eq!(
            ConsoleMode::parse("per-worktree"),
            Some(ConsoleMode::PerWorktree)
        );
        assert_eq!(
            ConsoleMode::parse("per_worktree"),
            Some(ConsoleMode::PerWorktree)
        );
    }

    /// A typo must not silently become a mode with different guarantees.
    #[test]
    fn an_unrecognised_mode_falls_back_rather_than_inventing_one() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "[console]\nmode = 'per worktree'\n");
        assert_eq!(ConsoleConfig::load(dir.path()).mode, ConsoleMode::Singular);
    }

    /// A backwards range would otherwise reach the allocator as an empty range
    /// and refuse every console as contention.
    #[test]
    fn a_backwards_port_range_is_clamped_not_left_empty() {
        let dir = tempfile::tempdir().unwrap();
        write_config(dir.path(), "[console]\nport = 5000\nport_end = 4000\n");
        let config = ConsoleConfig::load(dir.path());
        assert!(config.port_end >= config.port_start);
    }

    /// The point of `singular` is a URL the operator can bookmark.
    #[test]
    fn singular_pins_one_port_even_when_a_range_is_configured() {
        let dir = tempfile::tempdir().unwrap();
        write_config(
            dir.path(),
            "[console]\nmode = 'singular'\nport = 4173\nport_end = 4199\n",
        );
        let config = ConsoleConfig::load(dir.path());
        assert_eq!(config.effective_port_range(), (4173, 4173));
    }

    #[test]
    fn per_worktree_allocates_from_the_whole_range() {
        let dir = tempfile::tempdir().unwrap();
        write_config(
            dir.path(),
            "[console]\nmode = 'per_worktree'\nport = 4173\nport_end = 4199\n",
        );
        assert_eq!(
            ConsoleConfig::load(dir.path()).effective_port_range(),
            (4173, 4199)
        );
    }

    /// The exclusive key is the whole mechanism: without it a second launch
    /// would take another port and succeed.
    #[test]
    fn singular_reserves_an_exclusive_key_so_a_second_launch_cannot_start() {
        let config = ConsoleConfig::default();
        let request =
            console_request(&config, "repo-key", Path::new("/w"), "run", None).expect("request");
        match &requirement(&request, CONSOLE_EXCLUSIVE_KEY)
            .expect("exclusive key")
            .resource
        {
            HostResourceKind::ExclusiveKey { name } => assert_eq!(name, "console:repo-key"),
            other => panic!("expected an exclusive key, got {other:?}"),
        }
        match &requirement(&request, CONSOLE_PORT_KEY)
            .expect("port")
            .resource
        {
            HostResourceKind::TcpPort { start, end } => assert_eq!((*start, *end), (4173, 4173)),
            other => panic!("expected a port, got {other:?}"),
        }
    }

    #[test]
    fn per_worktree_reserves_a_port_a_namespace_and_a_bounded_slot() {
        let config = ConsoleConfig {
            mode: ConsoleMode::PerWorktree,
            pool_limit: 3,
            ..ConsoleConfig::default()
        };
        let request =
            console_request(&config, "repo-key", Path::new("/w"), "run", None).expect("request");
        assert!(
            requirement(&request, CONSOLE_EXCLUSIVE_KEY).is_none(),
            "per_worktree must not take the singleton key, or it would serialise the fleet"
        );
        match &requirement(&request, CONSOLE_SLOT_KEY)
            .expect("slot")
            .resource
        {
            HostResourceKind::Capacity {
                pool, units, limit, ..
            } => {
                assert_eq!(pool, "console:repo-key");
                assert_eq!((*units, *limit), (1, 3));
            }
            other => panic!("expected capacity, got {other:?}"),
        }
        assert!(requirement(&request, CONSOLE_NAMESPACE_KEY).is_some());
    }

    /// Two worktrees of one repository share the pool and the repository key,
    /// but must not share backing state.
    #[test]
    fn two_worktrees_share_a_pool_but_get_distinct_namespaces() {
        let config = ConsoleConfig {
            mode: ConsoleMode::PerWorktree,
            ..ConsoleConfig::default()
        };
        let first = console_request(&config, "repo", Path::new("/a"), "run", None).unwrap();
        let second = console_request(&config, "repo", Path::new("/b"), "run", None).unwrap();
        assert_eq!(first.repository, second.repository);
        assert_ne!(first.worktree_fingerprint, second.worktree_fingerprint);
        let namespace =
            |request: &HostResourceRequest| match &requirement(request, CONSOLE_NAMESPACE_KEY)
                .unwrap()
                .resource
            {
                HostResourceKind::Namespace { prefix } => prefix.clone(),
                other => panic!("expected a namespace, got {other:?}"),
            };
        assert_ne!(namespace(&first), namespace(&second));
    }

    /// A lease that reserves nothing would appear in the inventory as a
    /// coordinated console when the repository opted out of coordination.
    #[test]
    fn unmanaged_reserves_nothing_at_all() {
        let config = ConsoleConfig {
            mode: ConsoleMode::Unmanaged,
            ..ConsoleConfig::default()
        };
        assert!(console_request(&config, "repo", Path::new("/w"), "run", None).is_none());
    }

    #[test]
    fn the_primary_checkout_is_canonical_and_a_worktree_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let worktree = dir.path().join("wt");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let config = ConsoleConfig::default();
        assert!(console_identity(&config, "repo", &main, &main).canonical);
        assert!(!console_identity(&config, "repo", &main, &worktree).canonical);
    }

    fn lease(repository: &str, keys: &[(&str, &str)], fingerprint: &str) -> HostResourceLease {
        HostResourceLease {
            lease_id: "l".into(),
            request_id: "r".into(),
            repository: repository.into(),
            worktree_fingerprint: fingerprint.into(),
            run_id: "run".into(),
            generation: 1,
            state: HostLeaseState::Active,
            holder_pid: Some(1),
            created_at: 0,
            expires_at: 0,
            released_at: None,
            allocations: keys
                .iter()
                .map(|(key, value)| HostResourceAllocation {
                    key: (*key).into(),
                    kind: "tcp_port".into(),
                    value: (*value).into(),
                    units: None,
                    capacity_limit: None,
                })
                .collect(),
        }
    }

    /// Selection is by reservation, not by naming: a gate lease on the same
    /// repository is not a console.
    #[test]
    fn only_leases_that_reserved_a_console_resource_count_as_consoles() {
        let leases = vec![
            lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp-a"),
            lease("repo", &[("managed_cache", "x")], "fp-b"),
            lease("other", &[(CONSOLE_PORT_KEY, "4174")], "fp-c"),
        ];
        let found = console_leases(&leases, "repo");
        assert_eq!(found.len(), 1);
        assert_eq!(console_port(&found[0]), Some("4173"));
    }

    #[test]
    fn allow_parallel_bypasses_only_the_singleton_and_uses_the_range() {
        let config = ConsoleConfig {
            mode: ConsoleMode::Singular,
            port_start: 45_987,
            port_end: 45_999,
            ..ConsoleConfig::default()
        };
        let regular = console_request(&config, "repo", Path::new("/w"), "regular", None)
            .expect("regular request");
        assert!(requirement(&regular, CONSOLE_EXCLUSIVE_KEY).is_some());
        assert_eq!(
            match &requirement(&regular, CONSOLE_PORT_KEY).unwrap().resource {
                HostResourceKind::TcpPort { start, end } => (*start, *end),
                other => panic!("expected a port, got {other:?}"),
            },
            (45_987, 45_987)
        );

        let parallel =
            console_request_with_options(&config, "repo", Path::new("/w"), "parallel", None, true)
                .expect("parallel request");
        assert!(requirement(&parallel, CONSOLE_EXCLUSIVE_KEY).is_none());
        assert_eq!(
            match &requirement(&parallel, CONSOLE_PORT_KEY).unwrap().resource {
                HostResourceKind::TcpPort { start, end } => (*start, *end),
                other => panic!("expected a port, got {other:?}"),
            },
            (45_987, 45_999)
        );
    }

    #[test]
    fn console_revision_reports_exact_head_dirty_state_and_integration_drift() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(root.join("file.txt"), "initial\n").unwrap();
        git(&["add", "file.txt"]);
        git(&["commit", "-qm", "initial"]);
        git(&["branch", CONSOLE_INTEGRATION_REF]);
        std::fs::write(root.join("file.txt"), "ahead\n").unwrap();
        git(&["commit", "-qam", "ahead"]);
        let repo = GitRepo::discover(&root).unwrap();

        let clean = console_revision(&repo).unwrap();
        assert_eq!(clean.branch, "main");
        assert_eq!(clean.commit.len(), 40);
        assert!(!clean.dirty);
        assert_eq!(clean.integration_branch, CONSOLE_INTEGRATION_REF);
        assert_eq!(
            clean.integration_relation,
            ConsoleIntegrationRelation::Ahead
        );
        assert_eq!(clean.ahead_commits, 1);
        assert_eq!(clean.behind_commits, 0);

        std::fs::write(root.join("untracked.txt"), "local\n").unwrap();
        assert!(console_revision(&repo).unwrap().dirty);
    }

    fn marker_at(worktree: &Path) -> ConsoleMarkerRecord {
        let mut marker = ConsoleRuntimeMarker {
            schema_version: CONSOLE_MARKER_SCHEMA_VERSION,
            marker_digest: String::new(),
            request_id: "r".into(),
            lease_id: "l".into(),
            repository: "repo".into(),
            branch: "main".into(),
            commit: "0".repeat(40),
            dirty: false,
            worktree: worktree.to_string_lossy().into_owned(),
            worktree_fingerprint: "fp".into(),
            port: 4173,
            mode: ConsoleMode::Singular,
            canonical: false,
            parallel: false,
            integration_branch: CONSOLE_INTEGRATION_REF.into(),
            integration_head: None,
            integration_relation: ConsoleIntegrationRelation::Unavailable,
            ahead_commits: 0,
            behind_commits: 0,
        };
        marker.marker_digest = marker.content_digest();
        ConsoleMarkerRecord {
            path: PathBuf::from("/markers/console.json"),
            marker,
        }
    }

    /// The #374 field report: the worktree was removed, the supervisor and
    /// its server kept running, and inventory still listed an active console.
    #[test]
    fn a_console_whose_worktree_was_removed_is_stale_while_its_holder_lives() {
        let temp = tempfile::tempdir().unwrap();
        let removed = temp.path().join("removed-worktree");
        let lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        let health = classify_console(&lease, Some(&marker_at(&removed)), Some(true));
        assert_eq!(health.checkout, ConsoleCheckoutStatus::Missing);
        assert_eq!(
            health.stale_reasons,
            vec![ConsoleStaleReason::WorktreeMissing]
        );
        assert!(health.is_stale());
    }

    /// `git worktree remove` can leave ignored build output behind; a
    /// directory with no `.git` entry is not the checkout the console served.
    #[test]
    fn a_leftover_directory_without_git_is_not_a_present_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        let health = classify_console(&lease, Some(&marker_at(temp.path())), Some(true));
        assert_eq!(health.checkout, ConsoleCheckoutStatus::Missing);
    }

    #[test]
    fn a_console_serving_a_present_checkout_is_not_stale() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join(".git"), "gitdir: elsewhere\n").unwrap();
        let lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        let health = classify_console(&lease, Some(&marker_at(temp.path())), Some(true));
        assert_eq!(health.checkout, ConsoleCheckoutStatus::Present);
        assert!(!health.is_stale());
    }

    /// Without a verified marker the served path is unknown, which is not
    /// evidence of staleness on its own.
    #[test]
    fn a_console_without_a_marker_has_an_unknown_checkout() {
        let lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        let health = classify_console(&lease, None, Some(true));
        assert_eq!(health.checkout, ConsoleCheckoutStatus::Unknown);
        assert!(!health.is_stale());
    }

    #[test]
    fn a_dead_holder_and_an_expired_lease_are_each_reported() {
        let mut lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        lease.state = HostLeaseState::Quarantined;
        let health = classify_console(&lease, None, Some(false));
        assert_eq!(
            health.stale_reasons,
            vec![
                ConsoleStaleReason::HolderGone,
                ConsoleStaleReason::LeaseExpired
            ]
        );
    }

    /// This process started long after the epoch-0 lease, so where the
    /// platform reports wall-clock start times it reads as a reused pid, and
    /// elsewhere it is unproven rather than assumed to be the holder.
    #[test]
    fn a_holder_that_started_after_the_lease_reads_as_replaced() {
        let mut lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        lease.holder_pid = Some(std::process::id());
        let (after, before) = if cfg!(target_os = "macos") {
            (
                ConsoleHolderIdentity::Replaced,
                ConsoleHolderIdentity::Proven,
            )
        } else {
            (
                ConsoleHolderIdentity::Unproven,
                ConsoleHolderIdentity::Unproven,
            )
        };
        assert_eq!(console_holder_identity(&lease), after);
        lease.created_at = i64::MAX - 1_000;
        assert_eq!(console_holder_identity(&lease), before);
    }

    /// A pid that does not exist, or no recorded holder at all, never
    /// reads as proven.
    #[test]
    fn a_missing_or_unrecorded_holder_is_unproven() {
        let mut lease = lease("repo", &[(CONSOLE_PORT_KEY, "4173")], "fp");
        lease.holder_pid = None;
        assert_eq!(
            console_holder_identity(&lease),
            ConsoleHolderIdentity::Unproven
        );
        lease.holder_pid = Some(i32::MAX as u32);
        assert_eq!(
            console_holder_identity(&lease),
            ConsoleHolderIdentity::Unproven
        );
    }

    #[test]
    fn runtime_marker_digest_covers_revision_and_process_identity() {
        let config = ConsoleConfig {
            port_start: 45_986,
            ..ConsoleConfig::default()
        };
        let request = console_request(&config, "repo", Path::new("/w"), "run", Some(1)).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut coordinator =
            crate::HostResourceCoordinator::open(&temp.path().join("resources.db")).unwrap();
        let grant = coordinator.acquire(&request).unwrap();
        let revision = ConsoleRevision {
            branch: "main".into(),
            commit: "0123456789012345678901234567890123456789".into(),
            dirty: false,
            integration_branch: CONSOLE_INTEGRATION_REF.into(),
            integration_head: Some("0123456789012345678901234567890123456789".into()),
            integration_relation: ConsoleIntegrationRelation::Current,
            ahead_commits: 0,
            behind_commits: 0,
        };
        let marker = ConsoleRuntimeMarker::for_grant(
            &grant,
            "repo",
            Path::new("/w"),
            ConsoleMode::Singular,
            true,
            false,
            &revision,
        )
        .unwrap();
        assert_eq!(marker.port, 45_986);
        assert!(marker.is_content_addressed());
        let mut altered = marker.clone();
        altered.commit = "9876543210987654321098765432109876543210".into();
        assert!(!altered.is_content_addressed());
    }
}
