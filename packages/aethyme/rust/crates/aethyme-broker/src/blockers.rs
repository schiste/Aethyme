//! One registry for "why is this repository blocked right now, and what is
//! the one command that clears it".
//!
//! Coordination state lives in several stores that each grew their own ids,
//! healing rules and recovery verbs: the repository's `broker.db`, the
//! machine-wide `host-operations.db` and `host-resources.db`, gate pidfiles,
//! and the broker-action-required notice. Every one of them was a correct
//! barrier; what was missing was a single place that names all of them at
//! once, so a killed write that leaves two blockers (#286) is seen as two, and
//! an id printed by one store is accepted by the command that clears it
//! (#276).
//!
//! Collection is read-only. Clearing dispatches to the existing recovery code
//! for each kind wherever one exists, and refuses -- with the reason and the
//! flag it needs -- anything that could lose work or that needs an outcome
//! decision only an operator can make.

use crate::broker::shell_quote;
use crate::{Broker, BrokerOpError, GitRepo, OperationStatus, SessionStatus};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod action_required;
mod cleared;
mod collect;
mod dispatch;
mod errors;
mod gate_state;
mod leases;
mod matching;
mod names;
mod operations;
mod pairing;
#[cfg(test)]
#[path = "blockers_perf_tests.rs"]
mod perf_tests;
mod refusals;
mod scans;
mod session_lookup;
mod status;
mod unblock_gates;
mod unblock_leases;
mod unblock_operations;

use errors::host_read_error;
use errors::sha256_text;
use errors::source_error;
use errors::sqlite_error;
pub(crate) use matching::process_alive;
use matching::remote_key_matches;
use matching::short;
use pairing::is_write_recovery_half;
use pairing::name_the_other_half;
use pairing::paired_recovery;
use refusals::inspect_command;
use refusals::needs_outcome;
use refusals::outcome_and_reason;
use refusals::refuse;
use scans::gate_pidfiles;
use scans::unresolved_host_operations;
pub(crate) use status::idle_strip_blocker;
pub(crate) use status::status_advice;

/// Event recorded whenever `broker unblock` clears something.
pub const BLOCKER_CLEARED: &str = "broker.blocker.cleared";

/// How many cached failing verdicts one listing carries.
const GATE_CACHE_LIMIT: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    /// A repository coordinated operation in `outcome_unknown`.
    Operation,
    /// A host-ledger operation in `outcome_unknown`, or running with a dead
    /// holder, that no repository operation row accounts for.
    HostOperation,
    /// A quarantined host resource lease for this repository.
    ResourceLease,
    /// A path-lease recovery refusal from `broker unblock`.
    PathLease,
    /// A conclusive failing gate verdict the cache will reuse.
    GateCache,
    /// A gate pidfile whose process is gone.
    Pidfile,
    /// A `.aethyme/broker-action-required.md` notice in a session worktree.
    ActionRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerScope {
    Repo,
    Host,
    /// Only the session it names can act on it; other agents are not told.
    Session,
}

/// One current blocker, in one id namespace across every store.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Blocker {
    /// Stable id accepted by `aethyme broker unblock`.
    pub id: String,
    pub kind: BlockerKind,
    pub scope: BlockerScope,
    pub cause: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    /// The exact command that clears it.
    pub clear: String,
    pub safe_to_clear_automatically: bool,
    /// A read-only command whose answer decides the outcome `clear` asks for,
    /// when the store recorded enough to name one (#286).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inspect: Option<String>,
}

/// The command that clears a stale session's lease, and the pending work
/// that keeps `finish` from clearing it, when there is any.
#[derive(Clone)]
struct StaleLeaseRemedy {
    clear: String,
    pending: Option<String>,
}

/// A store the collection could not read. Reported rather than dropped: an
/// empty list must never mean "nothing blocks" when part of it was not read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockerSourceError {
    pub source: &'static str,
    pub error: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct BlockerReport {
    pub blockers: Vec<Blocker>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unavailable: Vec<BlockerSourceError>,
    /// Present when a write blocker and a quarantined resource lease block
    /// the repository together, as a killed coordinated write leaves them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired_recovery: Option<PairedRecovery>,
}

/// The ordered recovery for a write blocker and a quarantined resource lease
/// present together (#286). Clearing only the operation leaves the next push
/// waiting for a host slot; clearing only the lease leaves every remote write
/// refused. The remote is inspected first because the operation's clear takes
/// an outcome, which is a claim about the remote.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PairedRecovery {
    /// Every blocker in the pair, write blockers first.
    pub blockers: Vec<String>,
    /// The commands to run, in order.
    pub steps: Vec<String>,
}

/// A parsed blocker id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockerRef {
    Operation(i64),
    HostOperation(String),
    ResourceLease(String),
    PathLease(i64),
    GateCache { gate: String, tree: String },
    Pidfile { session_id: i64, gate: String },
    ActionRequired(i64),
}

/// Operator-supplied facts for `broker unblock`. None of them is ever guessed.
#[derive(Debug, Clone, Default)]
pub struct UnblockRequest {
    pub id: String,
    /// `Some(true)` for `--outcome succeeded`, `Some(false)` for `failed`.
    pub outcome: Option<bool>,
    pub reason: Option<String>,
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct UnblockReport {
    pub id: String,
    pub kind: BlockerKind,
    pub cleared: bool,
    /// What was done, in the words of the recovery path that did it.
    pub action: String,
    /// Write blockers and quarantined resource leases still present after
    /// clearing a write blocker or a resource lease, so clearing one half of
    /// a killed write never reads as a complete recovery (#286).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub still_blocked_by: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct UnblockRefusal {
    pub id: String,
    pub kind: BlockerKind,
    pub cleared: bool,
    pub reason: String,
    /// Flags the operator must add, when supplying them would be enough.
    pub required_flags: Vec<String>,
    /// True when the refusal is for want of an outcome decision.
    pub needs_outcome: bool,
}

#[derive(Debug, Clone)]
pub enum UnblockOutcome {
    Cleared(UnblockReport),
    Refused(UnblockRefusal),
}

const UNBLOCK: &str = "aethyme broker unblock";

const OUTCOME_FLAGS: &str = "--outcome <succeeded|failed> --reason \"<what the remote shows>\"";

struct HostOperationRow {
    operation_id: String,
    remote_key: String,
    status: String,
    holder_pid: i64,
}

struct GatePidfile {
    path: PathBuf,
    session_id: i64,
    gate: String,
    pid: Option<i64>,
    tree: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolving every component of a long-gone checkout path cost a share
    /// of every routine status while any host resource lease was
    /// quarantined; only a checkout that exists is resolved now, and the
    /// mapping is the same.
    fn init_repository(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "fixture"],
        ] {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
    }

    /// Routine `broker status` spent seconds in its `retention` phase and
    /// about one in `blockers_action_required` with nothing attributed under
    /// either: its retention is the cleanup retention summary, not the GC
    /// plan whose `gc_plan_*` spans it was expected to carry. Each step of
    /// both now records a span on the command's recorder.
    #[test]
    fn routine_status_attributes_retention_and_action_required_steps() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        init_repository(&root);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        broker.start_worktree("live checkout", None).unwrap();

        let recorder = crate::phase_telemetry::Recorder::default();
        let view = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.status_current(0).unwrap()
        };
        assert!(view.phase_timings_ms.contains_key("retention"));
        let (_, counts) = recorder.totals();
        for name in [
            "cleanup_retention_policy",
            "cleanup_retention_inventory",
            "cleanup_retention_closed_sessions",
            "cleanup_retention_inode_summary",
            "cleanup_retention_closed_worktrees",
            "cleanup_retention_oldest_closed",
            "cleanup_retention_gate_headroom",
            "cleanup_retention_reconciliation",
            "cleanup_retention_artifact_sweep",
            "blockers_action_required",
            "blockers_action_required_sessions",
            "blockers_action_required_notice_probe",
            "blockers_action_required_strip_marker",
        ] {
            assert!(counts.contains_key(name), "{name} missing from {counts:?}");
        }
    }

    #[test]
    fn resource_lease_owners_resolve_only_checkouts_that_exist() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        init_repository(&root);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let present = broker.start_worktree("present checkout", None).unwrap();
        let missing_path = temporary.path().join("gone/checkout");
        let missing = broker
            .store()
            .register_session(&crate::types::NewSession {
                worktree_path: missing_path.to_string_lossy().into_owned(),
                branch: "agent/gone".into(),
                origin: crate::SessionOrigin::Adopted,
                task: Some("gone checkout".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();

        let recorder = crate::phase_telemetry::Recorder::default();
        let mapped = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.sessions_by_worktree_fingerprint(true).unwrap()
        };
        let canonical = std::fs::canonicalize(&present.worktree_path).unwrap();
        let fingerprints = |id: i64| {
            mapped
                .iter()
                .filter(|(_, session_id, _)| *session_id == id)
                .map(|(fingerprint, _, _)| fingerprint.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fingerprints(present.id),
            vec![
                sha256_text(&present.worktree_path),
                sha256_text(&canonical.to_string_lossy()),
            ]
        );
        assert_eq!(
            fingerprints(missing.id),
            vec![sha256_text(&missing.worktree_path)]
        );
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("blockers_resource_lease_owner_canonicalized"),
            Some(&1),
            "{counts:?}"
        );

        // The recorded path digests alone never touch the filesystem for a
        // canonical form: a lease that matches one pays nothing extra.
        let recorder = crate::phase_telemetry::Recorder::default();
        let plain = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.sessions_by_worktree_fingerprint(false).unwrap()
        };
        assert!(
            plain
                .iter()
                .any(|(fingerprint, _, _)| *fingerprint == sha256_text(&present.worktree_path)),
            "the recorded path digest is always present"
        );
        assert!(
            !plain.iter().any(|(fingerprint, _, _)| *fingerprint
                == sha256_text(&canonical.to_string_lossy())
                && *fingerprint != sha256_text(&present.worktree_path)),
            "no canonical-only digest without include_canonical"
        );
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("blockers_resource_lease_owner_canonicalized"),
            None,
            "{counts:?}"
        );

        broker
            .store()
            .set_session_status(missing.id, crate::SessionStatus::Closed, None)
            .unwrap();
        let closed = broker.sessions_by_worktree_fingerprint(false).unwrap();
        assert_eq!(
            closed
                .iter()
                .find(|(_, id, _)| *id == missing.id)
                .map(|(_, _, status)| *status),
            Some(crate::SessionStatus::Closed)
        );
        broker
            .store()
            .set_session_status(missing.id, crate::SessionStatus::Cleaned, None)
            .unwrap();
        let cleaned = broker.sessions_by_worktree_fingerprint(false).unwrap();
        assert_eq!(
            cleaned
                .iter()
                .find(|(_, id, _)| *id == missing.id)
                .map(|(_, _, status)| *status),
            Some(crate::SessionStatus::Cleaned)
        );

        // A path may be reused after cleanup. The live owner must win over
        // the older cleaned record when a lease names that path's digest.
        let reused = broker
            .store()
            .register_session(&crate::types::NewSession {
                worktree_path: missing.worktree_path.clone(),
                branch: "agent/reused".into(),
                origin: crate::SessionOrigin::Adopted,
                task: Some("reused checkout".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let reused_mapping = broker.sessions_by_worktree_fingerprint(false).unwrap();
        assert_eq!(
            reused_mapping
                .iter()
                .find(|(fingerprint, _, _)| *fingerprint == sha256_text(&missing.worktree_path))
                .map(|(_, id, status)| (*id, *status)),
            Some((reused.id, crate::SessionStatus::Active))
        );
    }

    #[test]
    fn every_blocker_id_round_trips_through_one_namespace() {
        let hex = "2fe49869fe8c8bed0b3efa3e80482989";
        assert_eq!(BlockerRef::parse("op:7"), Ok(BlockerRef::Operation(7)));
        assert_eq!(
            BlockerRef::parse(&format!("hostop:{hex}")),
            Ok(BlockerRef::HostOperation(hex.into()))
        );
        assert_eq!(
            BlockerRef::parse("gatecache:rust-test@abc123"),
            Ok(BlockerRef::GateCache {
                gate: "rust-test".into(),
                tree: "abc123".into()
            })
        );
        assert_eq!(
            BlockerRef::parse("pidfile:12-rust-test"),
            Ok(BlockerRef::Pidfile {
                session_id: 12,
                gate: "rust-test".into()
            })
        );
        assert_eq!(BlockerRef::parse("lease:3"), Ok(BlockerRef::PathLease(3)));
        assert_eq!(
            BlockerRef::parse("resource:abc"),
            Ok(BlockerRef::ResourceLease("abc".into()))
        );
        assert_eq!(
            BlockerRef::parse("action:4"),
            Ok(BlockerRef::ActionRequired(4))
        );
        for bad in ["op:0", "op:x", "hostop:12", "gatecache:x", "nope:1", "7"] {
            assert!(BlockerRef::parse(bad).is_err(), "{bad} must not parse");
        }
    }

    #[test]
    fn inspect_names_the_refs_a_push_targeted_or_the_pr_a_write_touched() {
        let push = r#"["git","push","--atomic","origin","+abc:refs/heads/x","refs/tags/v1"]"#;
        assert_eq!(
            inspect_command(push, "o/r").as_deref(),
            Some("git ls-remote origin refs/heads/x refs/tags/v1")
        );
        assert_eq!(
            inspect_command(r#"["gh","pr","merge","12","--squash"]"#, "o/r").as_deref(),
            Some("gh pr view 12 --repo o/r --json state,headRefOid,mergedAt,autoMergeRequest")
        );
        // Stored command text is untrusted: every word is quoted for a paste.
        let hostile = r#"["git","push","or;igin","HEAD:refs/heads/$(touch x);it's"]"#;
        assert_eq!(
            inspect_command(hostile, "o/r").as_deref(),
            Some(r#"git ls-remote 'or;igin' 'refs/heads/$(touch x);it'\''s'"#)
        );
        assert_eq!(
            inspect_command(r#"["gh","pr","merge","12"]"#, "o/r;$(touch x)'").as_deref(),
            Some(
                r#"gh pr view 12 --repo 'o/r;$(touch x)'\''' --json state,headRefOid,mergedAt,autoMergeRequest"#
            )
        );
        // Pasted into a shell, the quoted words come back verbatim and run nothing.
        let words = inspect_command(hostile, "o/r")
            .unwrap()
            .replacen("git ls-remote ", "", 1);
        let sandbox = tempfile::tempdir().unwrap();
        let echoed = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf '%s\\n' {words}"))
            .current_dir(sandbox.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&echoed.stdout),
            "or;igin\nrefs/heads/$(touch x);it's\n"
        );
        assert!(
            !sandbox.path().join("x").exists(),
            "the paste ran a command"
        );
        assert_eq!(
            inspect_command(r#"["gh","pr","merge","1;id"]"#, "o/r"),
            None
        );
        for unnamed in [
            r#"["git","push"]"#,
            r#"["git","fetch","origin"]"#,
            r#"["gh","issue","create","--title","x"]"#,
            "not json",
        ] {
            assert_eq!(inspect_command(unnamed, "o/r"), None, "{unnamed}");
        }
    }

    #[test]
    fn a_process_that_exited_is_not_alive() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i64::from(child.id());
        child.wait().unwrap();
        assert!(!process_alive(pid));
        assert!(process_alive(i64::from(std::process::id())));
    }
}
