//! Repository-owned policy for committed graph artifacts.
//!
//! This policy models whether committed `.aethyme/graph/**` fragments are an
//! authoritative generated artifact matching the exact tree. Its verdict is
//! advice on every landing lane (#280, #292): a stale or unverifiable graph is
//! recorded and reported, and never refuses a submission, a gate run or a
//! brokered pull-request merge. Blocking coupled every landing to an optional
//! subsystem, and only one of the two lanes enforced it.

use aethyme_graph_indexer::{IndexerContext, WalkOptions, index_repo_to_disk, link_repo};
#[cfg(test)]
use aethyme_graph_storage::GraphAuthority;
use aethyme_graph_storage::{
    GRAPH_MANIFEST_RELPATH, GraphIntegrityPolicy, bootstrap_repo, committed_source_tree_digest,
    read_coverage, read_engine_version, write_graph_authority_manifest,
};
use std::path::Path;
use std::time::Duration;

mod advice;
mod disposable;
mod generation;
mod materialized;
mod names;
mod outcome;
mod policy;
mod snapshot;
mod unchanged;

#[cfg(test)]
#[cfg(test)]
pub(crate) use advice::verify_commit_for_advice;
pub(crate) use advice::verify_commit_for_advice_with_worktree_root_plan;
use disposable::hash_tree;
pub(crate) use disposable::verify_disposable_checkout;
pub(crate) use disposable::verify_disposable_checkout_of_tree;
use generation::verify_generation_checkout_with;
use materialized::verify_generation_checkout;
use materialized::verify_materialized_commit;
pub(crate) use policy::commit_has_committed_graph;
use policy::graph_error;
pub(crate) use policy::load_graph_policy_at_commit;
use snapshot::absent_graph_outcome;
use snapshot::preflight_graph_snapshot_slot;
pub(crate) use unchanged::verify_checkout_without_mutation;
pub(crate) use unchanged::verify_checkout_without_mutation_with_worktree_root_plan;

/// The directory committed graph fragments live in.
const GRAPH_DIRECTORY: &str = ".aethyme/graph";

/// The engine pin, read from the verified state.
const ENGINE_VERSION_PATH: &str = ".aethyme/engine-version";

/// The reason of a `stale` outcome for a tree with no committed graph at all.
pub(crate) const ABSENT_GRAPH_REASON: &str =
    "no committed graph fragments in tree; nothing to verify";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphIntegrityStatus {
    Disabled,
    Passed,
    Stale,
    Incompatible,
    Error,
}

/// What a graph-integrity outcome tells a reader, independent of how it was
/// reached. Only a verified match is `Fresh`; a check that could not reach a
/// verdict is `Unknown`, never `Fresh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphIntegrityVerdict {
    Disabled,
    Fresh,
    Stale,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphIntegrityOutcome {
    pub status: GraphIntegrityStatus,
    pub enforced: bool,
    pub tree_hash: String,
    pub policy_digest: String,
    pub engine_version: Option<String>,
    pub changed_paths: Vec<String>,
    pub reason: String,
}

/// How a graph verification hashes the checkout it regenerates in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeHashing {
    /// The full hash: every tracked file re-read.
    Full,
    /// The stat-seeded hash, for a checkout the broker created itself and
    /// that nothing but this verification writes to: it equals the full hash
    /// (see `GitRepo::working_tree_hash_observation_for_fresh_checkout`) and
    /// takes the full hash itself whenever it cannot prove that.
    Seeded,
}

/// What an absent-graph check looks at besides the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GraphSubject {
    /// Only the commit: the checkout was just materialized from it, so its
    /// files are the commit's.
    Commit,
    /// The checkout's working state (HEAD, index and untracked files), which
    /// the general path verifies through a synthetic commit.
    WorkingState,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "graph integrity {status:?} for tree {tree_hash} under policy {policy_digest}: {reason}; changed paths: {changed_paths:?}"
)]
pub struct GraphIntegrityRejection {
    pub status: GraphIntegrityStatus,
    pub tree_hash: String,
    pub policy_digest: String,
    pub changed_paths: Vec<String>,
    pub reason: String,
}

impl From<GraphIntegrityOutcome> for GraphIntegrityRejection {
    fn from(outcome: GraphIntegrityOutcome) -> Self {
        Self {
            status: outcome.status,
            tree_hash: outcome.tree_hash,
            policy_digest: outcome.policy_digest,
            changed_paths: outcome.changed_paths,
            reason: outcome.reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn outcome(status: GraphIntegrityStatus) -> GraphIntegrityOutcome {
        GraphIntegrityOutcome {
            status,
            enforced: true,
            tree_hash: "0123456789abcdef0123456789abcdef01234567".into(),
            policy_digest: "digest".into(),
            engine_version: None,
            changed_paths: Vec::new(),
            reason: "reason".into(),
        }
    }

    /// #280: only a verified match is fresh. A check that could not reach a
    /// verdict reads as unknown, never as fresh, and both it and a stale
    /// verdict carry advice; the JSON carries `verdict` and `advice`.
    #[test]
    fn verdicts_map_to_advice_and_unknown_is_never_fresh() {
        let cases = [
            (
                GraphIntegrityStatus::Disabled,
                GraphIntegrityVerdict::Disabled,
                false,
            ),
            (
                GraphIntegrityStatus::Passed,
                GraphIntegrityVerdict::Fresh,
                false,
            ),
            (
                GraphIntegrityStatus::Stale,
                GraphIntegrityVerdict::Stale,
                true,
            ),
            (
                GraphIntegrityStatus::Incompatible,
                GraphIntegrityVerdict::Unknown,
                true,
            ),
            (
                GraphIntegrityStatus::Error,
                GraphIntegrityVerdict::Unknown,
                true,
            ),
        ];
        for (status, verdict, advised) in cases {
            let outcome = outcome(status);
            assert_eq!(outcome.verdict(), verdict, "{status:?}");
            assert_eq!(outcome.advice().is_some(), advised, "{status:?}");
            let json = serde_json::to_value(&outcome).unwrap();
            assert_eq!(json["verdict"], verdict.as_str());
            assert_eq!(json["status"], status.as_str());
            assert_eq!(json.get("advice").is_some(), advised, "{json}");
        }
    }

    /// The pull-request lane's check never fails: a head that is not
    /// available locally is an `unknown` verdict, not an error that could
    /// stop the merge (#292).
    #[test]
    fn an_unavailable_pull_request_head_is_unknown_not_an_error() {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        write_config(
            repo.path(),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        );
        std::fs::write(repo.path().join("a.txt"), "a\n").unwrap();
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-qm", "init"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let outcome = verify_commit_for_advice(
            repo.path(),
            &checkout,
            "1111111111111111111111111111111111111111",
        )
        .expect("an authoritative policy always yields an outcome");
        assert_eq!(outcome.verdict(), GraphIntegrityVerdict::Unknown);
        assert!(
            outcome.reason.contains("not available locally"),
            "{}",
            outcome.reason
        );
    }

    #[test]
    fn the_pull_request_lane_says_nothing_without_an_authoritative_policy() {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(repo.path().join("a.txt"), "a\n").unwrap();
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-qm", "init"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let head = checkout.head_commit().unwrap();
        assert!(verify_commit_for_advice(repo.path(), &checkout, &head).is_none());
    }

    fn write_config(root: &Path, body: &str) {
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(root.join(aethyme_graph_storage::GRAPH_CONFIG_RELPATH), body).unwrap();
    }

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn indexed_context(root: &Path) -> IndexerContext {
        let checkout = crate::GitRepo::discover(root).unwrap();
        let source_revision = checkout.head_commit().unwrap();
        let source_tree_digest = committed_source_tree_digest(root, &source_revision).unwrap();
        IndexerContext::new("fixture", root.to_path_buf(), env!("CARGO_PKG_VERSION"))
            .unwrap()
            .with_source_revision(&source_revision)
            .unwrap()
            .with_source_tree_digest(&source_tree_digest)
            .unwrap()
    }

    fn graph_repo() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-b", "main"]);
        git(repo.path(), &["config", "user.name", "Graph Test"]);
        git(repo.path(), &["config", "user.email", "graph@example.test"]);
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(
            repo.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 42 }\n",
        )
        .unwrap();
        write_config(
            repo.path(),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        );
        bootstrap_repo(repo.path(), env!("CARGO_PKG_VERSION")).unwrap();
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-m", "fixture source"]);
        let context = indexed_context(repo.path());
        index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
        link_repo(&context).unwrap();
        write_graph_authority_manifest(repo.path(), "HEAD", "fixture", env!("CARGO_PKG_VERSION"))
            .unwrap();
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-m", "fixture graph"]);
        repo
    }

    #[test]
    fn affected_gate_selection_does_not_wait_for_graph_integrity_slot() {
        let repo = graph_repo();
        std::fs::write(
            repo.path().join(".aethyme/gates.toml"),
            "[[gate]]\nname = 'source-check'\ncommand = 'true'\ntriggers = ['src/**']\n",
        )
        .unwrap();
        git(repo.path(), &["add", ".aethyme/gates.toml"]);
        git(repo.path(), &["commit", "-m", "configure source gate"]);

        let mut setup = crate::Broker::open(repo.path()).unwrap();
        let session = setup.start_worktree("inspection", None).unwrap();
        drop(setup);
        std::fs::write(
            Path::new(&session.worktree_path).join("src/lib.rs"),
            "pub fn answer() -> u8 { 43 }\n",
        )
        .unwrap();

        let held =
            crate::verification::ExactTreeVerificationSlot::acquire(repo.path(), "graph-integrity")
                .unwrap();
        let root = repo.path().to_path_buf();
        let session_id = session.id;
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut broker = crate::Broker::open(&root).unwrap();
            sender
                .send(broker.affected_gates_with_timings(session_id))
                .unwrap();
        });

        let selected = receiver.recv_timeout(std::time::Duration::from_secs(30));
        drop(held);
        let report = selected
            .expect("affected-gate inspection waited on graph-integrity verification")
            .unwrap();
        worker.join().unwrap();

        assert_eq!(
            report.selected_gates,
            vec![("source-check".to_string(), Some("src/lib.rs".to_string()))]
        );
        assert_eq!(report.phase_timings_ms.lock_wait, 0);
    }

    #[test]
    fn missing_configuration_disables_graph_authority() {
        let repo = tempfile::tempdir().unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        assert_eq!(policy.authority, GraphAuthority::Disabled);
        assert!(!policy.enforces_committed_fragments());
    }

    #[test]
    fn unrelated_configuration_preserves_the_disabled_default() {
        let repo = tempfile::tempdir().unwrap();
        write_config(repo.path(), "[promote]\nmode = 'auto'\n");
        assert_eq!(
            GraphIntegrityPolicy::load(repo.path()).unwrap(),
            GraphIntegrityPolicy::default()
        );
    }

    #[test]
    fn committed_fragment_authority_is_explicit() {
        let repo = tempfile::tempdir().unwrap();
        write_config(
            repo.path(),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'example'\n",
        );
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        assert!(policy.enforces_committed_fragments());
        assert_eq!(policy.repository.as_deref(), Some("example"));
    }

    #[test]
    fn invalid_authority_refuses_instead_of_guessing() {
        let repo = tempfile::tempdir().unwrap();
        write_config(repo.path(), "[graph]\nauthority = 'magic'\n");
        let error = GraphIntegrityPolicy::load(repo.path()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("expected disabled or committed_fragments")
        );
    }

    #[test]
    fn non_string_authority_refuses() {
        let repo = tempfile::tempdir().unwrap();
        write_config(repo.path(), "[graph]\nauthority = true\n");
        let error = GraphIntegrityPolicy::load(repo.path()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("graph.authority must be a string")
        );
    }

    #[test]
    fn committed_authority_requires_an_explicit_repository_namespace() {
        let repo = tempfile::tempdir().unwrap();
        write_config(repo.path(), "[graph]\nauthority = 'committed_fragments'\n");
        let error = GraphIntegrityPolicy::load(repo.path()).unwrap_err();
        assert!(error.to_string().contains("graph.repository is required"));
    }

    #[test]
    fn invalid_repository_namespace_refuses() {
        let repo = tempfile::tempdir().unwrap();
        write_config(
            repo.path(),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'owner:repo'\n",
        );
        let error = GraphIntegrityPolicy::load(repo.path()).unwrap_err();
        assert!(error.to_string().contains("contain no ':'"));
    }

    #[test]
    fn a_disabled_policy_reports_the_known_tree_without_hashing_the_checkout() {
        let repo = tempfile::tempdir().unwrap();
        let checkout = graph_less_checkout(repo.path());
        let policy = GraphIntegrityPolicy::default();
        assert!(!policy.enforces_committed_fragments());
        let full = verify_disposable_checkout(&checkout, &policy);
        let head_tree = checkout
            .commit_tree_id(&checkout.head_commit().unwrap())
            .unwrap();
        assert_eq!(full.tree_hash, head_tree);
        // The checkout is not hashed: the tree it was made from is reported.
        // A different value proves nothing re-derived it from the files.
        let marker = "0123456789abcdef0123456789abcdef01234567";
        let known = verify_disposable_checkout_of_tree(&checkout, &policy, marker);
        assert_eq!(known.tree_hash, marker);
        let with_head_tree = verify_disposable_checkout_of_tree(&checkout, &policy, &head_tree);
        assert_eq!(with_head_tree, full, "same outcome as the full path");
    }

    #[test]
    fn an_enforced_policy_still_verifies_the_checkout_in_full() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        // A tree HEAD does not carry: the general path, which hashes the
        // checkout itself, decides.
        let marker = "0123456789abcdef0123456789abcdef01234567";
        let outcome = verify_disposable_checkout_of_tree(&checkout, &policy, marker);
        assert_eq!(outcome, verify_disposable_checkout(&checkout, &policy));
        assert_eq!(outcome.status, GraphIntegrityStatus::Passed);
        assert_ne!(outcome.tree_hash, marker);
    }

    fn head_tree(checkout: &crate::GitRepo) -> String {
        checkout
            .commit_tree_id(&checkout.head_commit().unwrap())
            .unwrap()
    }

    #[test]
    fn an_enforced_policy_with_the_known_tree_matches_the_full_verification() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let known = verify_disposable_checkout_of_tree(&checkout, &policy, &head_tree(&checkout));
        assert_eq!(known.status, GraphIntegrityStatus::Passed, "{known:?}");
        assert_eq!(known, verify_disposable_checkout(&checkout, &policy));
    }

    #[test]
    fn a_stale_graph_with_the_known_tree_matches_the_full_verification() {
        let repo = graph_repo();
        std::fs::write(
            repo.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 43 }\n",
        )
        .unwrap();
        git(repo.path(), &["add", "src/lib.rs"]);
        git(repo.path(), &["commit", "-m", "change source only"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let known = verify_disposable_checkout_of_tree(&checkout, &policy, &head_tree(&checkout));
        assert_eq!(known.status, GraphIntegrityStatus::Stale, "{known:?}");
        assert!(
            known
                .changed_paths
                .iter()
                .any(|path| path == ".aethyme/graph/src/lib.rs.bin")
        );
        assert_eq!(known, verify_disposable_checkout(&checkout, &policy));
    }

    /// A repository that declares committed fragments but has none
    /// committed, with or without the engine pin.
    fn enforced_repo_without_graph(pin: bool) -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-b", "main"]);
        git(repo.path(), &["config", "user.name", "Graph Test"]);
        git(repo.path(), &["config", "user.email", "graph@example.test"]);
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(
            repo.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 42 }\n",
        )
        .unwrap();
        write_config(
            repo.path(),
            "[graph]\nauthority = 'committed_fragments'\nrepository = 'fixture'\n",
        );
        if pin {
            bootstrap_repo(repo.path(), env!("CARGO_PKG_VERSION")).unwrap();
            std::fs::remove_dir_all(repo.path().join(GRAPH_DIRECTORY)).unwrap();
        }
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-m", "enrolled, never refreshed"]);
        repo
    }

    /// The full path's outcome for HEAD, bypassing every shortcut: the
    /// fragments regenerated in an isolated copy and compared.
    fn full_regeneration_outcome(
        checkout: &crate::GitRepo,
        policy: &GraphIntegrityPolicy,
    ) -> GraphIntegrityOutcome {
        let _guard = crate::git::graph_verification_git_guard();
        let temporary = tempfile::tempdir().unwrap();
        let head = checkout.head_commit().unwrap();
        let generated = checkout
            .isolated_checkout_at(&temporary.path().join("repository"), &head)
            .unwrap();
        verify_generation_checkout(&generated, policy)
    }

    fn recorded<T>(run: impl FnOnce() -> T) -> (T, std::collections::BTreeMap<String, u64>) {
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let value = run();
        drop(installed);
        (value, recorder.totals().1)
    }

    #[test]
    fn a_declared_graph_with_none_committed_is_stale_without_regenerating() {
        let repo = enforced_repo_without_graph(true);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let tree = head_tree(&checkout);
        let (outcome, counts) =
            recorded(|| verify_disposable_checkout_of_tree(&checkout, &policy, &tree));
        assert_eq!(outcome.status, GraphIntegrityStatus::Stale, "{outcome:?}");
        assert!(outcome.enforced);
        assert_eq!(outcome.reason, ABSENT_GRAPH_REASON);
        assert_eq!(outcome.changed_paths, [GRAPH_DIRECTORY]);
        assert_eq!(outcome.tree_hash, tree);
        assert_eq!(
            outcome.engine_version.as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert!(outcome.advice().unwrap().contains("has none committed"));
        assert!(
            counts.contains_key("graph_integrity_absent_tree"),
            "{counts:?}"
        );
        for span in [
            "graph_integrity_isolate",
            "graph_integrity_index",
            "graph_integrity_link",
            "graph_integrity_tree_hash",
        ] {
            assert!(!counts.contains_key(span), "{span} ran: {counts:?}");
        }

        // The full regeneration reaches the same verdict, pin and tree.
        let full = full_regeneration_outcome(&checkout, &policy);
        assert_eq!(full.status, outcome.status, "{full:?}");
        assert_eq!(full.tree_hash, outcome.tree_hash);
        assert_eq!(full.engine_version, outcome.engine_version);
        assert!(
            full.changed_paths
                .iter()
                .any(|path| path == aethyme_graph_storage::GRAPH_MANIFEST_RELPATH),
            "{:?}",
            full.changed_paths
        );

        // The general (working-state) path takes the same shortcut.
        let (general, counts) = recorded(|| verify_disposable_checkout(&checkout, &policy));
        assert_eq!(general, outcome);
        assert!(!counts.contains_key("graph_integrity_index"), "{counts:?}");
    }

    #[test]
    fn a_declared_graph_without_a_pin_is_incompatible_as_the_full_path_says() {
        let repo = enforced_repo_without_graph(false);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let tree = head_tree(&checkout);
        let (outcome, counts) =
            recorded(|| verify_disposable_checkout_of_tree(&checkout, &policy, &tree));
        assert_eq!(
            outcome.status,
            GraphIntegrityStatus::Incompatible,
            "{outcome:?}"
        );
        assert!(
            counts.contains_key("graph_integrity_absent_tree"),
            "{counts:?}"
        );
        assert_eq!(outcome, full_regeneration_outcome(&checkout, &policy));
    }

    #[test]
    fn a_working_state_with_graph_files_takes_the_full_path() {
        let repo = enforced_repo_without_graph(true);
        std::fs::create_dir_all(repo.path().join(GRAPH_DIRECTORY)).unwrap();
        std::fs::write(repo.path().join(".aethyme/graph/new.bin"), b"fragment").unwrap();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let (_, counts) = recorded(|| verify_disposable_checkout(&checkout, &policy));
        assert!(
            !counts.contains_key("graph_integrity_absent_tree"),
            "{counts:?}"
        );
        assert!(counts.contains_key("graph_integrity_index"), "{counts:?}");
    }

    #[test]
    fn an_ignored_graph_directory_takes_the_full_path() {
        // Regenerated fragments Git ignores are invisible to the tree hash,
        // so `stale` is not certain there.
        let repo = enforced_repo_without_graph(true);
        std::fs::write(repo.path().join(".gitignore"), ".aethyme/graph/\n").unwrap();
        git(repo.path(), &["add", ".gitignore"]);
        git(repo.path(), &["commit", "-m", "ignore the graph"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let tree = head_tree(&checkout);
        let (_, counts) =
            recorded(|| verify_disposable_checkout_of_tree(&checkout, &policy, &tree));
        assert!(
            !counts.contains_key("graph_integrity_absent_tree"),
            "{counts:?}"
        );
        assert!(counts.contains_key("graph_integrity_index"), "{counts:?}");
    }

    /// A committed checkout with no graph policy.
    fn graph_less_checkout(root: &Path) -> crate::GitRepo {
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(status.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-qm", "init"]);
        crate::GitRepo::discover(root).unwrap()
    }

    #[test]
    fn fresh_committed_fragments_match_the_exact_tree() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let outcome = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(outcome.status, GraphIntegrityStatus::Passed);
        assert_eq!(outcome.verdict(), GraphIntegrityVerdict::Fresh);
        assert!(outcome.advice().is_none());
        assert!(outcome.changed_paths.is_empty());
    }

    #[test]
    fn managed_linked_verification_preserves_the_original_checkout() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let common = checkout.git_common_dir().unwrap();
        aethyme_graph_storage::mark_broker_managed_graph(&common).unwrap();
        let linked_owner = tempfile::tempdir().unwrap();
        let linked_path = linked_owner.path().join("linked");
        let head = checkout.head_commit().unwrap();
        let linked = checkout.worktree_add_detached(&linked_path, &head).unwrap();
        assert!(aethyme_graph_storage::ensure_isolated_graph_write(linked.root()).is_err());
        let before_tree = linked.working_tree_hash().unwrap();
        let before_fragment =
            std::fs::read(linked.root().join(".aethyme/graph/src/lib.rs.bin")).unwrap();
        let policy = GraphIntegrityPolicy::load(linked.root()).unwrap();
        let fresh = verify_disposable_checkout(&linked, &policy);
        assert_eq!(fresh.status, GraphIntegrityStatus::Passed, "{fresh:?}");
        assert_eq!(fresh.tree_hash, before_tree);
        std::fs::write(
            linked.root().join("src/lib.rs"),
            "pub fn answer() -> u8 { 44 }\n",
        )
        .unwrap();
        let dirty_tree = linked.working_tree_hash().unwrap();
        let stale = verify_disposable_checkout(&linked, &policy);
        assert_eq!(stale.status, GraphIntegrityStatus::Stale, "{stale:?}");
        assert_eq!(stale.tree_hash, dirty_tree);
        assert_eq!(linked.head_commit().unwrap(), head);
        assert_eq!(linked.working_tree_hash().unwrap(), dirty_tree);
        assert_eq!(
            std::fs::read(linked.root().join(".aethyme/graph/src/lib.rs.bin")).unwrap(),
            before_fragment
        );
        assert!(aethyme_graph_storage::ensure_isolated_graph_write(linked.root()).is_err());
        checkout
            .worktree_remove_registered(&linked_path, true)
            .unwrap();
    }

    /// The pull-request lane checks a commit, not a worktree: a fresh head
    /// reads as fresh, and a stale one as stale with advice (#292).
    #[test]
    fn the_pull_request_lane_checks_the_head_commit() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let fresh = checkout.head_commit().unwrap();
        let outcome = verify_commit_for_advice(repo.path(), &checkout, &fresh).unwrap();
        assert_eq!(
            outcome.verdict(),
            GraphIntegrityVerdict::Fresh,
            "{outcome:?}"
        );

        std::fs::write(
            repo.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 44 }\n",
        )
        .unwrap();
        git(repo.path(), &["add", "src/lib.rs"]);
        git(repo.path(), &["commit", "-m", "change source only"]);
        let stale = checkout.head_commit().unwrap();
        let outcome = verify_commit_for_advice(repo.path(), &checkout, &stale).unwrap();
        assert_eq!(
            outcome.verdict(),
            GraphIntegrityVerdict::Stale,
            "{outcome:?}"
        );
        assert!(outcome.advice().is_some());
        assert_eq!(
            checkout.head_commit().unwrap(),
            stale,
            "the check never moves the caller's checkout"
        );
    }

    #[test]
    fn stale_source_change_is_detected_by_regenerated_fragment_bytes() {
        let repo = graph_repo();
        std::fs::write(
            repo.path().join("src/lib.rs"),
            "pub fn answer() -> u8 { 43 }\n",
        )
        .unwrap();
        git(repo.path(), &["add", "src/lib.rs"]);
        git(repo.path(), &["commit", "-m", "change source only"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let outcome = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(outcome.status, GraphIntegrityStatus::Stale);
        assert_eq!(outcome.verdict(), GraphIntegrityVerdict::Stale);
        assert!(
            outcome
                .changed_paths
                .iter()
                .any(|path| path == ".aethyme/graph/src/lib.rs.bin")
        );
    }

    #[test]
    fn corrupted_and_deleted_fragments_are_stale_and_deterministic() {
        let repo = graph_repo();
        let fragment = repo.path().join(".aethyme/graph/src/lib.rs.bin");
        std::fs::write(&fragment, b"corrupted graph bytes").unwrap();
        git(repo.path(), &["add", ".aethyme/graph"]);
        git(repo.path(), &["commit", "-m", "corrupt graph fragment"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let corrupted = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(corrupted.status, GraphIntegrityStatus::Stale);
        assert_eq!(
            corrupted.changed_paths,
            vec![".aethyme/graph/src/lib.rs.bin"]
        );

        git(repo.path(), &["checkout", "HEAD^", "--", ".aethyme/graph"]);
        std::fs::remove_file(&fragment).unwrap();
        git(repo.path(), &["add", ".aethyme/graph"]);
        git(repo.path(), &["commit", "-m", "delete graph fragment"]);
        let deleted = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(deleted.status, GraphIntegrityStatus::Stale);
        assert_eq!(deleted.changed_paths, corrupted.changed_paths);
        assert_eq!(deleted.policy_digest, corrupted.policy_digest);
    }

    #[test]
    fn source_rename_is_stale_until_fragments_are_refreshed() {
        let repo = graph_repo();
        git(repo.path(), &["mv", "src/lib.rs", "src/renamed.rs"]);
        git(
            repo.path(),
            &["commit", "-m", "rename source without graph"],
        );
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let stale = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(stale.status, GraphIntegrityStatus::Stale);
        assert_eq!(
            stale.changed_paths,
            vec![
                ".aethyme/graph/_index/src.lib.ndjson",
                ".aethyme/graph/_index/src.renamed.ndjson",
                ".aethyme/graph/coverage.json",
                ".aethyme/graph/manifest.json",
                ".aethyme/graph/src/lib.rs.bin",
                ".aethyme/graph/src/renamed.rs.bin",
                ".aethyme/graph/units.ndjson"
            ]
        );

        let context = indexed_context(repo.path());
        std::fs::remove_dir_all(repo.path().join(".aethyme/graph")).unwrap();
        bootstrap_repo(repo.path(), env!("CARGO_PKG_VERSION")).unwrap();
        index_repo_to_disk(&context, &WalkOptions::default()).unwrap();
        link_repo(&context).unwrap();
        write_graph_authority_manifest(repo.path(), "HEAD", "fixture", env!("CARGO_PKG_VERSION"))
            .unwrap();
        assert_eq!(
            verify_disposable_checkout(&checkout, &policy).status,
            GraphIntegrityStatus::Passed
        );
    }

    #[test]
    fn binary_only_changes_are_visible_in_coverage_artifacts() {
        let repo = graph_repo();
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let unchanged = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(unchanged.status, GraphIntegrityStatus::Passed);

        std::fs::write(repo.path().join("asset.bin"), [0_u8, 159, 146, 150]).unwrap();
        let binary_only = verify_disposable_checkout(&checkout, &policy);
        assert_eq!(binary_only.status, GraphIntegrityStatus::Stale);
        assert_eq!(
            binary_only.changed_paths,
            vec![
                ".aethyme/graph/coverage.json",
                ".aethyme/graph/manifest.json"
            ]
        );
        assert_ne!(binary_only.tree_hash, unchanged.tree_hash);
        assert_eq!(binary_only.policy_digest, unchanged.policy_digest);
    }

    /// A pin that disagrees with the running version is not by itself a
    /// verdict.
    ///
    /// It used to refuse outright, which meant a repository could be blocked by
    /// which binary happened to be installed rather than by anything committed.
    /// Fragments that still regenerate to the verification tree are current, so
    /// the pin's disagreement must not override that evidence.
    #[test]
    fn a_stale_engine_pin_alone_does_not_refuse() {
        let repo = graph_repo();
        std::fs::write(repo.path().join(".aethyme/engine-version"), "0.0.1\n").unwrap();
        git(repo.path(), &["add", ".aethyme/engine-version"]);
        git(repo.path(), &["commit", "-m", "old graph pin"]);
        let checkout = crate::GitRepo::discover(repo.path()).unwrap();
        let policy = GraphIntegrityPolicy::load(repo.path()).unwrap();
        let outcome = verify_disposable_checkout(&checkout, &policy);
        assert_ne!(
            outcome.status,
            GraphIntegrityStatus::Incompatible,
            "a version string must not decide this on its own"
        );
    }
}
