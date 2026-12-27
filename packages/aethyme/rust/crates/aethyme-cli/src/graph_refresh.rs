//! Version-safe lifecycle for repository-authoritative graph fragments.
//!
//! Planning always regenerates from committed `HEAD` in a disposable clone.
//! It never reads source or graph bytes from the invoking worktree, and its
//! serialized contract contains no absolute paths or source contents.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aethyme_broker::{Broker, GitRepo, GraphIntegrityStatus, SessionStatus};
use aethyme_engine::store::redb::graph_store::GraphStore;
use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
use aethyme_graph_storage::{
    GRAPH_CONFIG_RELPATH, GRAPH_COVERAGE_RELPATH, GRAPH_MANIFEST_RELPATH, GRAPH_UNITS_RELPATH,
    GraphAuthorityManifest, GraphCoverage, GraphEntityCounts, GraphIntegrityPolicy,
    GraphLifecycleObservability, GraphStoreArtifactCache, GraphStoreCacheKey, GraphUnit,
    bootstrap_repo, committed_source_tree_digest, decode_units, graph_fragment_set_digest,
    read_coverage, read_engine_version, write_graph_authority_manifest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod active_files;
mod arguments;
mod command;
mod committed_graph;
mod crash_injection;
mod disk_usage;
mod execute;
mod file_changes;
mod file_modes;
mod fragments;
mod git_commands;
mod journal;
mod materialize;
mod plan_build;
mod policy_state;
mod preconditions;
mod proposal;
mod refresh_state;
mod render;
mod render_measurements;
mod status_inspect;
mod units_page;
mod values;
use active_files::{active_path_matches, atomic_replace, read_active_file, sync_parent};
use arguments::{has_flag, option_path, optional_option, required_option};
pub(crate) use command::{handles, run};
#[cfg(test)]
use committed_graph::git_blob_batch;
use committed_graph::{committed_artifact, committed_coverage, committed_graph_files};
use crash_injection::crash_after_applied_file_for_test;
use disk_usage::{collect_regular_files, directory_regular_file_bytes, file_len};
use execute::{execute, recover};
use file_changes::{compare_graph_files, path_crosses_symlink, paths_overlap, same_file};
use file_modes::{file_mode, set_mode};
use fragments::{
    filesystem_graph_files, graph_files_bytes, regenerate_fragments, validate_fragment_authority,
};
use git_commands::{git, git_bytes};
use journal::{apply_journal_forward, rollback_journal, verify_journal_after, write_journal};
use materialize::{materialize, materialize_exact_store};
use plan_build::build_plan;
use policy_state::{
    compatibility_blockers, engine_version_at_commit, graph_compatibility, graph_policy_at_commit,
};
use preconditions::broker_preconditions;
#[cfg(test)]
use preconditions::broker_preconditions_required;
use refresh_state::{acquire_refresh_lock, journal_path};
use render::{render_plan_text, render_status, render_units_text};
use render_measurements::{render_cache_text, render_change_summary, render_performance_text};
use status_inspect::derived_store_state;
use units_page::read_units_page;
use values::{now_ms, sha256, short, validate_digest};

const PLAN_SCHEMA_VERSION: u32 = 1;
const UNITS_PAGE_MAX: usize = 1_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphMaterializationReport {
    schema_version: u32,
    canonical_repository: String,
    source_head: String,
    fragment_status: GraphIntegrityStatus,
    action: DerivedStoreAction,
    file_count: usize,
    elapsed_ms: u128,
    work: GraphLifecycleWork,
    performance: GraphLifecycleObservability,
    cache: GraphMaterializationCache,
    coverage: GraphCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphMaterializationCache {
    status: GraphMaterializationCacheStatus,
    key_sha256: Option<String>,
    artifact_bytes: u64,
}

impl Default for GraphMaterializationCache {
    fn default() -> Self {
        Self {
            status: GraphMaterializationCacheStatus::NotNeeded,
            key_sha256: None,
            artifact_bytes: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum GraphMaterializationCacheStatus {
    NotNeeded,
    Unavailable,
    Hit,
    MissStored,
    MissUnstored,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
struct GraphLifecycleWork {
    disposable_clones: u32,
    source_index_runs: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphStatusReport {
    schema_version: u32,
    canonical_repository: String,
    source: GraphSourceState,
    policy: GraphPolicyState,
    installed: InstalledGraphRuntime,
    fragments: FragmentState,
    derived_store: DerivedStoreState,
    compatibility: GraphRefreshCompatibility,
    /// Fragment transport/integrity only; it does not establish useful content.
    transport_healthy: bool,
    healthy: bool,
    action_required: bool,
    safe_to_refresh: bool,
    refresh_plan_required: bool,
    blockers: Vec<String>,
    diagnosis: Option<String>,
    next_action: String,
    work: GraphLifecycleWork,
    performance: GraphLifecycleObservability,
    coverage: GraphCoverage,
    question_capabilities: aethyme_graph_storage::question_capabilities::GraphQuestionCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphUnitsPage {
    schema_version: u32,
    source_revision: String,
    indexed_revision: String,
    coverage_mode: String,
    safe_to_use: bool,
    gaps: Vec<String>,
    items: Vec<GraphUnit>,
    next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct UnitCursor {
    schema_version: u32,
    source_revision: String,
    path: String,
    start_offset: u64,
}

struct GraphStatusInspector;

struct GraphMaterializationPlan {
    canonical_repository: String,
    source_head: String,
    fragment_status: GraphIntegrityStatus,
    action: DerivedStoreAction,
    committed_files: BTreeMap<String, GraphFileBytes>,
    work: GraphLifecycleWork,
    performance: GraphLifecycleObservability,
    coverage: GraphCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphRefreshPlan {
    schema_version: u32,
    plan_sha256: String,
    canonical_repository: String,
    source: GraphSourceState,
    policy: GraphPolicyState,
    installed: InstalledGraphRuntime,
    fragments: FragmentState,
    derived_store: DerivedStoreState,
    changes: Vec<GraphFileChange>,
    dirty_paths: Vec<String>,
    applied_uncommitted_paths: Vec<String>,
    overlapping_dirty_paths: Vec<String>,
    disjoint_dirty_paths: Vec<String>,
    active_sessions: Vec<GraphSessionPrecondition>,
    relevant_leases: Vec<GraphLeasePrecondition>,
    compatibility: GraphRefreshCompatibility,
    safe_to_execute: bool,
    blockers: Vec<String>,
    next_action: String,
    work: GraphLifecycleWork,
    performance: GraphLifecycleObservability,
    cache: GraphMaterializationCache,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphSourceState {
    head_sha: String,
    tree_sha: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphPolicyState {
    authority: aethyme_broker::GraphAuthority,
    repository: Option<String>,
    policy_sha256: String,
    pinned_engine_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct InstalledGraphRuntime {
    router_version: String,
    linked_engine_version: String,
    graph_indexer_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct FragmentState {
    status: GraphIntegrityStatus,
    existing_file_count: usize,
    proposed_file_count: usize,
    changed_file_count: usize,
    working_tree_matches_proposal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DerivedStoreState {
    status: DerivedStoreStatus,
    indexed_commit: Option<String>,
    action: DerivedStoreAction,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DerivedStoreStatus {
    Disabled,
    Missing,
    Current,
    Stale,
    Unreadable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DerivedStoreAction {
    None,
    MaterializeAfterFragmentVerification,
    ReplaceAfterFragmentVerification,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum GraphFileAction {
    Create,
    Update,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphFileChange {
    path: String,
    action: GraphFileAction,
    before_sha256: Option<String>,
    after_sha256: Option<String>,
    before_mode: Option<String>,
    after_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphSessionPrecondition {
    session_id: i64,
    status: SessionStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct GraphLeasePrecondition {
    session_id: i64,
    path: String,
    kind: aethyme_broker::LeaseKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum GraphRefreshCompatibility {
    Compatible,
    AuthorityDisabled,
    MissingEnginePin,
    VersionMismatch,
}

struct BuiltPlan {
    plan: GraphRefreshPlan,
    existing_files: BTreeMap<String, GraphFileBytes>,
    proposed_files: BTreeMap<String, GraphFileBytes>,
}

struct ProposedRepository {
    _temporary: tempfile::TempDir,
    root: PathBuf,
}

struct ExactFragmentRepository {
    _temporary: tempfile::TempDir,
    root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphFileBytes {
    bytes: Vec<u8>,
    mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphRefreshJournal {
    schema_version: u32,
    plan_sha256: String,
    source_head: String,
    canonical_repository: String,
    engine_version: String,
    entries: Vec<GraphRefreshJournalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphRefreshJournalEntry {
    path: String,
    before: Option<GraphFileBytes>,
    after: Option<GraphFileBytes>,
}

struct GraphRefreshLock {
    file: File,
}

#[cfg(unix)]
impl Drop for GraphRefreshLock {
    fn drop(&mut self) {
        // SAFETY: `self.file` is still owned by `self` for the duration of
        // `drop`, so the descriptor is valid. `flock` takes it by value and
        // dereferences nothing. Discarding the result is deliberate: an unlock
        // failure cannot be acted on here, and closing the descriptor releases
        // the lock.
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

struct GraphStoreMaterialization {
    phase: aethyme_graph_storage::GraphPhaseObservation,
    counts: GraphEntityCounts,
    cache: GraphMaterializationCache,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethyme_graph_storage::GITATTRIBUTES_CONTENT;

    #[test]
    fn batched_blob_reads_do_not_deadlock_when_both_pipes_exceed_capacity() {
        let temporary = tempfile::tempdir().unwrap();
        git(temporary.path(), &["init", "-q"]).unwrap();

        let mut child = Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(temporary.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&vec![b'x'; 2_048])
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let oid = String::from_utf8(output.stdout).unwrap().trim().to_string();

        // The request stream and response stream both exceed ordinary pipe
        // capacities. A write-all-then-read implementation blocks forever.
        let blobs = git_blob_batch(temporary.path(), vec![oid.as_str(); 4_096]).unwrap();
        assert_eq!(blobs.len(), 4_096);
        assert!(blobs.iter().all(|blob| blob.len() == 2_048));
    }

    /// The refresh runs inside a session's worktree, so counting that session as
    /// a concurrent writer makes the blocker unsatisfiable for a solo agent: the
    /// only way to clear it is closing your own session, which moves the
    /// ownership baseline and costs the session its pending commits (#294).
    /// Other sessions must keep blocking -- their edits are invisible from here.
    #[test]
    fn refresh_liveness_ignores_the_session_that_owns_this_checkout() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q"]).unwrap();
        git(root, &["config", "user.name", "Graph Refresh Test"]).unwrap();
        git(
            root,
            &["config", "user.email", "graph-refresh@example.test"],
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        )
        .unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-qm", "fixture"]).unwrap();

        let mut broker = Broker::open(root).unwrap();
        let mine = broker.adopt(root, Some("owns this checkout")).unwrap();

        // A planned path is required for the lease scan; its value is irrelevant
        // here because the assertion is about which sessions are reported.
        let planned = BTreeSet::from([".aethyme/graph/manifest.json".to_string()]);

        let (sessions, _) = broker_preconditions(root, &planned).unwrap();
        assert!(
            !sessions.iter().any(|s| s.session_id == mine.id),
            "the session owning this checkout must not block its own refresh, got {sessions:?}"
        );

        // A session on a different worktree is exactly what the check is for.
        let elsewhere = root.join("other-worktree");
        git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                elsewhere.to_str().unwrap(),
                "-b",
                "other",
            ],
        )
        .unwrap();
        let other = broker
            .adopt(&elsewhere, Some("a different checkout"))
            .unwrap();

        let (sessions, _) = broker_preconditions(root, &planned).unwrap();
        assert!(
            !sessions.iter().any(|s| s.session_id == mine.id),
            "the owning session must still be excluded, got {sessions:?}"
        );
        assert!(
            sessions.iter().any(|s| s.session_id == other.id),
            "a session on another worktree must still block, got {sessions:?}"
        );
    }

    #[test]
    fn external_database_and_missing_managed_database_do_not_skip_preconditions() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("repo");
        let common = root.join(".git");
        std::fs::create_dir_all(&common).unwrap();
        let database = temporary.path().join("external.db");
        assert!(!broker_preconditions_required(&root, &common, &database).unwrap());
        std::fs::write(&database, b"fixture").unwrap();
        assert!(broker_preconditions_required(&root, &common, &database).unwrap());
        assert!(!root.join(aethyme_broker::BROKER_DB_RELPATH).exists());
        std::fs::remove_file(&database).unwrap();
        std::fs::write(
            common.join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER),
            b"fixture",
        )
        .unwrap();
        assert!(broker_preconditions_required(&root, &common, &database).is_err());
    }

    #[test]
    fn regeneration_bootstraps_graph_gitattributes() {
        let temporary = tempfile::tempdir().unwrap();
        git(temporary.path(), &["init", "-q"]).unwrap();
        git(
            temporary.path(),
            &["config", "user.name", "Graph Refresh Test"],
        )
        .unwrap();
        git(
            temporary.path(),
            &["config", "user.email", "graph-refresh@example.test"],
        )
        .unwrap();
        std::fs::create_dir_all(temporary.path().join(".aethyme")).unwrap();
        std::fs::write(
            temporary.path().join(".aethyme/config.toml"),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        )
        .unwrap();
        bootstrap_repo(temporary.path(), env!("CARGO_PKG_VERSION")).unwrap();
        std::fs::create_dir_all(temporary.path().join("src")).unwrap();
        std::fs::write(
            temporary.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 42 }\n",
        )
        .unwrap();
        git(temporary.path(), &["add", "."]).unwrap();
        git(temporary.path(), &["commit", "-qm", "fixture source"]).unwrap();

        let mut work = GraphLifecycleWork::default();
        let mut performance = GraphLifecycleObservability::default();
        regenerate_fragments(
            temporary.path(),
            "fixture",
            env!("CARGO_PKG_VERSION"),
            &mut work,
            &mut performance,
        )
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(temporary.path().join(".aethyme/graph/.gitattributes"))
                .unwrap(),
            GITATTRIBUTES_CONTENT
        );
        assert!(temporary.path().join(GRAPH_MANIFEST_RELPATH).is_file());
    }
}
