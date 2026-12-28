//! Lifecycle (#1211): up/down, rollback, destroy-before-release, orphan
//! sweep from the recorded commit. Every test has its own host database,
//! environment store and repository; nothing touches real host state.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::compile::{CompileContext, CompiledEnvironment, EnvironmentOwner, compile};
use super::lifecycle::{
    Lifecycle, LifecycleError, UpOptions, destroy_for_worktree_with, environment_owning_lease,
};
use super::spec::{EnvironmentsFile, HostEnvironmentsFile};
use super::store::{EnvironmentPhase, EnvironmentStore};
use super::{Loaded, parse_loaded};
use crate::managed_services::ManagedServicePhase;
use crate::resources::{HostLeaseState, HostResourceCoordinator};

struct Host {
    _dir: tempfile::TempDir,
    store: PathBuf,
    db: PathBuf,
    root: PathBuf,
    markers: PathBuf,
}

struct ProcessGroupCleanup {
    pgid: i32,
    armed: bool,
}

impl ProcessGroupCleanup {
    fn new(pgid: i32) -> Self {
        Self { pgid, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ProcessGroupCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // SAFETY: this group is read from the exact ProcessIdentity created
        // by the component under test; it cannot be the test process group.
        unsafe {
            libc::killpg(self.pgid, libc::SIGKILL);
        }
    }
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let markers = dir.path().join("markers");
        std::fs::create_dir_all(&markers).unwrap();
        Self {
            store: dir.path().join("environments.db"),
            db: dir.path().join("host.db"),
            root: dir.path().join("environments"),
            markers,
            _dir: dir,
        }
    }

    fn lifecycle(&self) -> Lifecycle {
        Lifecycle {
            store: EnvironmentStore::open(&self.store).unwrap(),
            coordinator: HostResourceCoordinator::open(&self.db).unwrap(),
            root: self.root.clone(),
            holder_pid: None,
            hook_timeout: Duration::from_secs(20),
            actor: "test".into(),
        }
    }

    fn active_leases(&self, env_id: &str) -> usize {
        HostResourceCoordinator::open(&self.db)
            .unwrap()
            .list(false)
            .unwrap()
            .iter()
            .filter(|l| l.run_id == env_id && l.state == HostLeaseState::Active)
            .count()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A repository whose destroy script lives in the tree, committed.
fn repository(markers: &Path, environments: &str) -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(repo.path().join("scripts")).unwrap();
    std::fs::write(
        repo.path().join("scripts/drop.sh"),
        "rm -f \"$MARKERS/$AETHYME_ENV_COMPONENT.provisioned\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
    std::fs::write(
        repo.path().join(".aethyme/environments.toml"),
        environments.replace("@MARKERS@", &markers.to_string_lossy()),
    )
    .unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "init"]);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    (repo, head)
}

fn snapshot(
    text: &str,
    profile: &str,
    worktree: &Path,
    commit: Option<String>,
) -> CompiledEnvironment {
    let loaded: Loaded<EnvironmentsFile> = parse_loaded(PathBuf::from("t"), "t", text);
    let file = loaded.value.unwrap_or_else(|d| panic!("{}", d.render()));
    let found = super::validate(&file, &HostEnvironmentsFile::default(), "t", "h");
    assert!(found.is_empty(), "{found:#?}");
    let fingerprint = crate::console::worktree_fingerprint(worktree);
    compile(
        &file,
        &HostEnvironmentsFile::default(),
        profile,
        "t",
        &CompileContext {
            repository: "repo-test".into(),
            owner: EnvironmentOwner::Worktree {
                fingerprint: fingerprint.clone(),
            },
            worktree_fingerprint: fingerprint,
            source_commit: commit,
            source_dirty: false,
            source_digest: String::new(),
        },
    )
    .unwrap()
}

fn options() -> UpOptions {
    UpOptions {
        wait: Duration::from_secs(2),
        reconfigure: false,
        recreate: Vec::new(),
    }
}

const STACK: &str = r#"
schema = 1
[pools.envs]
limit = 2

[[profiles]]
name = "backend"
units = 1

[[profiles.components]]
name = "db"
runtime = "hooks"
env = { MARKERS = "@MARKERS@" }
provision = 'touch "$MARKERS/db.provisioned"; echo "AETHYME_RECEIPT {\"database\":\"$AETHYME_ENV_NAMESPACE\"}"'
destroy = "sh scripts/drop.sh"

[[profiles.components]]
name = "api"
runtime = "process"
depends_on = ["db"]
listen = true
env = { MARKERS = "@MARKERS@" }
start = 'test -n "$AETHYME_ENV_RECEIPT_DB" && exec sleep 300'
health = { command = "true", timeout_seconds = 5, interval_ms = 50 }
"#;

#[test]
fn one_component_reserves_and_releases_multiple_named_ports() {
    let text = r#"
schema = 1
[[profiles]]
name = "isolated"
[[profiles.components]]
name = "stack"
runtime = "hooks"
ports = ["api", "db", "web"]
provision = 'test -n "$AETHYME_ENV_PORT_STACK_API" && test -n "$AETHYME_ENV_PORT_STACK_DB" && test -n "$AETHYME_ENV_PORT_STACK_WEB" && test "$AETHYME_ENV_PORT_STACK_API" != "$AETHYME_ENV_PORT_STACK_DB" && test "$AETHYME_ENV_PORT_STACK_API" != "$AETHYME_ENV_PORT_STACK_WEB" && test "$AETHYME_ENV_PORT_STACK_DB" != "$AETHYME_ENV_PORT_STACK_WEB"'
destroy = "true"
"#;
    let host = Host::new();
    let (repo, head) = repository(&host.markers, text);
    let snapshot = snapshot(text, "isolated", repo.path(), Some(head));
    let names = snapshot.variable_names(&snapshot.components[0]);
    assert!(names.contains(&"AETHYME_ENV_PORT_STACK_API".to_string()));
    assert!(names.contains(&"AETHYME_ENV_URL_STACK_API".to_string()));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Active);
    assert_eq!(host.active_leases(&record.env_id), 1);
    lifecycle.down(&record.env_id, None).unwrap();
    assert_eq!(host.active_leases(&record.env_id), 0);
}

#[test]
fn up_reserves_provisions_and_starts_and_a_second_up_is_the_same_environment() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let text = std::fs::read_to_string(repo.path().join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", repo.path(), Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Active);
    assert!(
        record
            .namespace
            .as_deref()
            .is_some_and(|ns| ns.starts_with(&record.env_id))
    );
    assert!(host.markers.join("db.provisioned").exists());
    assert_eq!(
        host.active_leases(&record.env_id),
        2,
        "reservation and capacity"
    );
    let components = lifecycle.store.components(&record.env_id).unwrap();
    let db = components.iter().find(|c| c.component == "db").unwrap();
    assert_eq!(
        db.receipt.as_ref().unwrap()["database"],
        record.namespace.clone().unwrap().as_str()
    );
    let api = components.iter().find(|c| c.component == "api").unwrap();
    assert_eq!(
        api.phase,
        ManagedServicePhase::Running,
        "the receipt reached the start command"
    );

    let again = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    assert_eq!(again.env_id, record.env_id);
    assert_eq!(again.namespace, record.namespace);
    assert_eq!(
        host.active_leases(&record.env_id),
        2,
        "no second reservation"
    );
    lifecycle.down(&record.env_id, None).unwrap();
}

#[test]
fn down_destroys_in_reverse_order_and_releases_leases_only_then() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let text = std::fs::read_to_string(repo.path().join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", repo.path(), Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    let api_identity: super::drivers::ComponentIdentity = serde_json::from_value(
        lifecycle
            .store
            .components(&record.env_id)
            .unwrap()
            .into_iter()
            .find(|c| c.component == "api")
            .unwrap()
            .identity
            .unwrap(),
    )
    .unwrap();
    let destroyed = lifecycle.down(&record.env_id, None).unwrap();
    assert_eq!(destroyed.phase, EnvironmentPhase::Destroyed);
    assert!(
        !host.markers.join("db.provisioned").exists(),
        "destroy hook ran"
    );
    assert_eq!(host.active_leases(&record.env_id), 0);
    assert!(
        !host.root.join(&record.env_id).exists(),
        "grants and logs removed"
    );
    if let super::drivers::ComponentIdentity::Process(process) = api_identity {
        assert_eq!(process.observe(), super::identity::Observation::Gone);
    }
    // Re-creating the same id gets fresh leases (request ids are per instance).
    let recreated = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    assert_eq!(recreated.env_id, record.env_id);
    assert_eq!(recreated.phase, EnvironmentPhase::Active);
    lifecycle.down(&record.env_id, None).unwrap();
}

#[test]
fn a_failed_provision_rolls_back_what_it_provisioned() {
    let host = Host::new();
    let text = format!(
        r#"
schema = 1
[pools.envs]
limit = 2
[[profiles]]
name = "p"
units = 1
[[profiles.components]]
name = "first"
runtime = "hooks"
provision = 'touch "{m}/first"'
destroy = 'rm -f "{m}/first"'
[[profiles.components]]
name = "second"
runtime = "hooks"
depends_on = ["first"]
provision = "echo second-cannot-provision >&2; exit 9"
destroy = "true"
"#,
        m = host.markers.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    match lifecycle.up(&snapshot, worktree.path(), None, None, &options()) {
        Err(LifecycleError::Driver(error)) => assert_eq!(error.code(), "hook_failed"),
        other => panic!("{other:?}"),
    }
    let record = lifecycle.store.get(&snapshot.env_id).unwrap().unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Failed);
    assert_eq!(record.last_error.as_ref().unwrap()["code"], "hook_failed");
    assert!(
        !host.markers.join("first").exists(),
        "first was rolled back"
    );
    assert_eq!(
        host.active_leases(&record.env_id),
        1,
        "capacity released, reservation kept"
    );
    let first = lifecycle
        .store
        .components(&record.env_id)
        .unwrap()
        .into_iter()
        .find(|c| c.component == "first")
        .unwrap();
    assert_eq!(
        first.phase,
        ManagedServicePhase::Intent,
        "a retry provisions it again"
    );
    lifecycle.down(&record.env_id, None).unwrap();
    assert_eq!(host.active_leases(&record.env_id), 0);
}

#[test]
fn timed_out_provision_rolls_back_the_attempted_component() {
    let host = Host::new();
    let text = format!(
        r#"
schema = 1
[pools.envs]
limit = 2
[[profiles]]
name = "p"
units = 1
[[profiles.components]]
name = "worker"
runtime = "hooks"
hook_timeout_seconds = 1
provision = 'touch "{m}/started"; sleep 30'
destroy = 'rm -f "{m}/started"; touch "{m}/destroyed"'
"#,
        m = host.markers.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    assert!(matches!(
        lifecycle.up(&snapshot, worktree.path(), None, None, &options()),
        Err(LifecycleError::Driver(_))
    ));
    let record = lifecycle.store.get(&snapshot.env_id).unwrap().unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Failed);
    assert!(host.markers.join("destroyed").exists());
    assert!(!host.markers.join("started").exists());
    assert_eq!(
        record.last_error.unwrap()["rollback_errors"],
        serde_json::json!([])
    );
    assert_eq!(host.active_leases(&record.env_id), 1);
    lifecycle.down(&record.env_id, None).unwrap();
}

#[test]
fn failed_provision_rollback_retains_capacity_until_down_succeeds() {
    let host = Host::new();
    let text = format!(
        r#"
schema = 1
[pools.envs]
limit = 2
[[profiles]]
name = "p"
units = 1
[[profiles.components]]
name = "worker"
runtime = "hooks"
provision = 'touch "{m}/started"; exit 9'
destroy = 'test -f "{m}/allow_destroy" && rm -f "{m}/started"'
"#,
        m = host.markers.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    assert!(matches!(
        lifecycle.up(&snapshot, worktree.path(), None, None, &options()),
        Err(LifecycleError::Driver(_))
    ));
    let record = lifecycle.store.get(&snapshot.env_id).unwrap().unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Failed);
    assert_eq!(
        record.last_error.as_ref().unwrap()["rollback_errors"][0]["component"],
        "worker"
    );
    assert!(host.markers.join("started").exists());
    assert_eq!(host.active_leases(&record.env_id), 2);
    std::fs::write(host.markers.join("allow_destroy"), "").unwrap();
    lifecycle.down(&record.env_id, None).unwrap();
    assert!(!host.markers.join("started").exists());
    assert_eq!(host.active_leases(&record.env_id), 0);
}

#[test]
fn an_unhealthy_start_stops_what_started_and_keeps_provisioned_data() {
    let host = Host::new();
    let text = format!(
        r#"
schema = 1
[pools.envs]
limit = 2
[[profiles]]
name = "p"
units = 1
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = 'touch "{m}/db"'
destroy = 'rm -f "{m}/db"'
[[profiles.components]]
name = "api"
runtime = "process"
depends_on = ["db"]
start = "exec sleep 300"
health = {{ command = "false", timeout_seconds = 1, interval_ms = 50 }}
"#,
        m = host.markers.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    match lifecycle.up(&snapshot, worktree.path(), None, None, &options()) {
        Err(LifecycleError::Driver(error)) => assert_eq!(error.code(), "unhealthy"),
        other => panic!("{other:?}"),
    }
    let record = lifecycle.store.get(&snapshot.env_id).unwrap().unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Failed);
    assert!(
        host.markers.join("db").exists(),
        "provisioned data is kept for a retry"
    );
    assert_eq!(host.active_leases(&record.env_id), 1, "capacity released");
    lifecycle.down(&record.env_id, None).unwrap();
    assert!(!host.markers.join("db").exists());
}

#[test]
fn a_failed_rollback_stop_keeps_identity_and_capacity_for_down_retry() {
    let host = Host::new();
    let text = format!(
        r#"
schema = 1
[pools.envs]
limit = 2
[[profiles]]
name = "p"
units = 1
[[profiles.components]]
name = "worker"
runtime = "process"
env = {{ MARKERS = "{m}" }}
start = 'sleep 300 & echo "$$" > "$MARKERS/worker-leader.pid"; echo "$!" > "$MARKERS/worker-child.pid"; sleep 0.2'
health = {{ command = 'test -s "$MARKERS/worker-leader.pid" && test -s "$MARKERS/worker-child.pid"', timeout_seconds = 2, interval_ms = 50 }}
[[profiles.components]]
name = "failed"
runtime = "process"
depends_on = ["worker"]
env = {{ MARKERS = "{m}" }}
start = 'leader=$(cat "$MARKERS/worker-leader.pid"); while kill -0 "$leader" 2>/dev/null; do sleep 0.01; done; exit 9'
health = {{ command = "false", timeout_seconds = 2, interval_ms = 50 }}
"#,
        m = host.markers.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    let up = lifecycle.up(&snapshot, worktree.path(), None, None, &options());

    let child_pid: i32 = std::fs::read_to_string(host.markers.join("worker-child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: the PID came from the background child started by this fixture.
    let process_group = unsafe { libc::getpgid(child_pid) };
    assert!(process_group > 0, "fixture child has no process group");
    let mut cleanup = ProcessGroupCleanup::new(process_group);

    let failed_start = match up {
        Err(LifecycleError::Driver(error)) => error,
        other => panic!("expected the second start to fail, got {other:?}"),
    };
    assert_eq!(failed_start.code(), "start_exited");
    let record = lifecycle.store.get(&snapshot.env_id).unwrap().unwrap();
    assert_eq!(record.phase, EnvironmentPhase::Failed);
    assert!(
        record.capacity_lease_id.is_some(),
        "capacity remains leased"
    );
    assert_eq!(host.active_leases(&record.env_id), 2);
    let start_error = record.last_error.as_ref().unwrap();
    assert_eq!(start_error["component"], "failed");
    assert_eq!(start_error["rollback_errors"][0]["component"], "worker");
    assert_eq!(
        start_error["rollback_errors"][0]["code"],
        "identity_unproven"
    );

    let worker = lifecycle
        .store
        .components(&record.env_id)
        .unwrap()
        .into_iter()
        .find(|component| component.component == "worker")
        .unwrap();
    assert_eq!(worker.phase, ManagedServicePhase::Running);
    let saved_identity = worker.identity.clone().expect("running identity retained");
    let identity: super::drivers::ComponentIdentity =
        serde_json::from_value(saved_identity.clone()).unwrap();
    let super::drivers::ComponentIdentity::Process(process) = identity else {
        panic!("worker should have a process identity");
    };
    assert_eq!(process.pgid, process_group);
    assert_eq!(process.observe(), super::identity::Observation::Unproven);

    assert!(matches!(
        lifecycle.up(&snapshot, worktree.path(), None, None, &options()),
        Err(LifecycleError::WrongPhase {
            phase: "failed",
            ..
        })
    ));
    let refused_retry = lifecycle.store.get(&record.env_id).unwrap().unwrap();
    assert_eq!(refused_retry.phase_generation, record.phase_generation);
    assert_eq!(refused_retry.capacity_lease_id, record.capacity_lease_id);
    assert_eq!(host.active_leases(&record.env_id), 2);
    assert_eq!(
        lifecycle
            .store
            .components(&record.env_id)
            .unwrap()
            .into_iter()
            .find(|component| component.component == "worker")
            .unwrap()
            .identity,
        Some(saved_identity.clone())
    );

    let first_down = lifecycle.down(&record.env_id, None);
    assert!(first_down.is_err(), "down must retry the retained identity");
    let after_failed_down = lifecycle.store.get(&record.env_id).unwrap().unwrap();
    assert_eq!(after_failed_down.phase, EnvironmentPhase::DestroyFailed);
    assert_eq!(host.active_leases(&record.env_id), 2);
    let worker_after_down = lifecycle
        .store
        .components(&record.env_id)
        .unwrap()
        .into_iter()
        .find(|component| component.component == "worker")
        .unwrap();
    assert_eq!(worker_after_down.phase, ManagedServicePhase::Running);
    assert_eq!(worker_after_down.identity, Some(saved_identity));

    // Resolve the test's deliberately orphaned child; the same retained
    // identity is now provably gone, so a second down can finish cleanup.
    // SAFETY: this is the process group verified from the stored identity.
    unsafe {
        libc::killpg(process_group, libc::SIGKILL);
    }
    for _ in 0..80 {
        if !super::identity::group_exists(process_group) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!super::identity::group_exists(process_group));
    cleanup.disarm();
    let destroyed = lifecycle.down(&record.env_id, None).unwrap();
    assert_eq!(destroyed.phase, EnvironmentPhase::Destroyed);
    assert_eq!(host.active_leases(&record.env_id), 0);
}

#[test]
fn a_failed_destroy_keeps_the_leases_and_generic_release_is_refused() {
    let host = Host::new();
    let gate = host.markers.join("allow-destroy");
    let text = format!(
        r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = "true"
destroy = 'test -f "{gate}" || {{ echo destroy-blocked >&2; exit 4; }}'
"#,
        gate = gate.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, worktree.path(), None, None, &options())
        .unwrap();
    assert!(lifecycle.down(&record.env_id, None).is_err());
    let failed = lifecycle.store.get(&record.env_id).unwrap().unwrap();
    assert_eq!(failed.phase, EnvironmentPhase::DestroyFailed);
    assert!(
        failed.last_error.unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("destroy-blocked")
    );
    assert_eq!(
        host.active_leases(&record.env_id),
        1,
        "never released without destroy"
    );
    let lease = failed.reservation_lease_id.unwrap();
    assert_eq!(
        environment_owning_lease(&host.store, &lease)
            .unwrap()
            .as_deref(),
        Some(record.env_id.as_str()),
        "resources release/reconcile can see the owner and refuse"
    );

    std::fs::write(&gate, "").unwrap();
    let retried = lifecycle.down(&record.env_id, None).unwrap();
    assert_eq!(retried.phase, EnvironmentPhase::Destroyed);
    assert_eq!(host.active_leases(&record.env_id), 0);
    assert_eq!(environment_owning_lease(&host.store, &lease).unwrap(), None);
}

#[test]
fn abandon_releases_without_destroy_and_records_what_may_have_leaked() {
    let host = Host::new();
    let text = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = 'echo "AETHYME_RECEIPT {\"database\":\"x\"}"'
destroy = "exit 1"
"#;
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, worktree.path(), None, None, &options())
        .unwrap();
    let abandoned = lifecycle
        .down(&record.env_id, Some("database dropped by hand"))
        .unwrap();
    assert_eq!(abandoned.phase, EnvironmentPhase::Destroyed);
    assert_eq!(host.active_leases(&record.env_id), 0);
    let history = lifecycle.store.transitions(&record.env_id, 50).unwrap();
    let last = history.last().unwrap();
    assert_eq!(last.reason, "abandoned");
    let detail = last.detail.as_ref().unwrap();
    assert_eq!(detail["reason"], "database dropped by hand");
    assert_eq!(detail["possibly_leaked"][0]["receipt"]["database"], "x");
}

/// #1521: an orphan whose destroy keeps failing is retried with backoff,
/// not on every supervisor tick.
#[test]
fn a_failing_orphan_destroy_backs_off() {
    let host = Host::new();
    let text = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = "true"
destroy = "exit 1"
"#;
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, worktree.path(), None, None, &options())
        .unwrap();
    drop(worktree);

    assert_eq!(
        lifecycle.sweep_orphans().unwrap(),
        vec![record.env_id.clone()]
    );
    assert_eq!(
        lifecycle.store.get(&record.env_id).unwrap().unwrap().phase,
        EnvironmentPhase::DestroyFailed
    );
    assert!(
        lifecycle.sweep_orphans().unwrap().is_empty(),
        "the next tick waits out the backoff"
    );
    assert_eq!(super::lifecycle::destroy_retry_backoff_ms(1), 30_000);
    assert_eq!(super::lifecycle::destroy_retry_backoff_ms(4), 240_000);
    assert_eq!(
        super::lifecycle::destroy_retry_backoff_ms(40),
        30 * 60 * 1000
    );
}

/// A checkout moved into the trash (its path is gone, the directory lives on
/// under another name) leaves its environments to the orphan sweep: this is
/// what `environments_pending` relies on.
#[test]
fn the_sweep_reaps_environments_of_a_checkout_moved_into_the_trash() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("wt");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &linked.to_string_lossy(),
            &head,
        ],
    );
    let text = std::fs::read_to_string(linked.join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", &linked, Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, &linked, Some(repo.path()), None, &options())
        .unwrap();
    assert!(lifecycle.sweep_orphans().unwrap().is_empty(), "path exists");

    let trash = worktrees.path().join(".trash");
    std::fs::create_dir_all(&trash).unwrap();
    std::fs::rename(&linked, trash.join("entry")).unwrap();
    let acted = lifecycle.sweep_orphans().unwrap();
    assert_eq!(acted, vec![record.env_id.clone()]);
    assert_eq!(
        lifecycle.store.get(&record.env_id).unwrap().unwrap().phase,
        EnvironmentPhase::Destroyed
    );
}

/// #1211 acceptance: the owner dies and the worktree is deleted by hand;
/// the sweep still runs every destroy, from an export of the recorded
/// commit, and releases the leases.
#[test]
fn the_sweep_destroys_an_orphan_from_its_recorded_commit() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("wt");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &linked.to_string_lossy(),
            &head,
        ],
    );
    let text = std::fs::read_to_string(linked.join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", &linked, Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, &linked, Some(repo.path()), None, &options())
        .unwrap();
    assert!(host.markers.join("db.provisioned").exists());

    std::fs::remove_dir_all(&linked).unwrap();
    let acted = lifecycle.sweep_orphans().unwrap();
    assert_eq!(acted, vec![record.env_id.clone()]);
    let swept = lifecycle.store.get(&record.env_id).unwrap().unwrap();
    assert_eq!(
        swept.phase,
        EnvironmentPhase::Destroyed,
        "{:?}",
        swept.last_error
    );
    assert!(
        !host.markers.join("db.provisioned").exists(),
        "scripts/drop.sh ran from the exported commit"
    );
    assert_eq!(host.active_leases(&record.env_id), 0);
}

#[test]
fn worktree_removal_destroys_its_environments_or_is_refused() {
    let host = Host::new();
    let gate = host.markers.join("allow");
    let text = format!(
        r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = "true"
destroy = 'test -f "{gate}"'
"#,
        gate = gate.display()
    );
    let worktree = tempfile::tempdir().unwrap();
    let snapshot = snapshot(&text, "p", worktree.path(), None);
    let record = host
        .lifecycle()
        .up(&snapshot, worktree.path(), None, None, &options())
        .unwrap();
    let refused = destroy_for_worktree_with(&host.store, &host.db, &host.root, worktree.path());
    assert!(
        refused
            .as_ref()
            .is_err_and(|reason| reason.contains(&record.env_id)),
        "{refused:?}"
    );
    std::fs::write(&gate, "").unwrap();
    let destroyed =
        destroy_for_worktree_with(&host.store, &host.db, &host.root, worktree.path()).unwrap();
    assert_eq!(destroyed, vec![record.env_id.clone()]);
    let other = tempfile::tempdir().unwrap();
    assert!(
        destroy_for_worktree_with(&host.store, &host.db, &host.root, other.path())
            .unwrap()
            .is_empty(),
        "unrelated worktrees are untouched"
    );
}

#[test]
fn ownership_and_worktree_removal_fail_closed_for_unreadable_environment_store() {
    let worktree = tempfile::tempdir().unwrap();

    let missing = Host::new();
    assert_eq!(
        environment_owning_lease(&missing.store, "lease").unwrap(),
        None
    );
    assert!(
        destroy_for_worktree_with(&missing.store, &missing.db, &missing.root, worktree.path())
            .unwrap()
            .is_empty(),
        "a confirmed-absent store remains a no-op"
    );

    let corrupt = Host::new();
    std::fs::write(&corrupt.store, b"not a SQLite database").unwrap();
    assert!(environment_owning_lease(&corrupt.store, "lease").is_err());
    assert!(
        destroy_for_worktree_with(&corrupt.store, &corrupt.db, &corrupt.root, worktree.path(),)
            .is_err()
    );

    let incompatible = Host::new();
    let connection = rusqlite::Connection::open(&incompatible.store).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); \
             INSERT INTO meta(key, value) VALUES ('schema_version', '999');",
        )
        .unwrap();
    drop(connection);
    assert!(environment_owning_lease(&incompatible.store, "lease").is_err());
    assert!(
        destroy_for_worktree_with(
            &incompatible.store,
            &incompatible.db,
            &incompatible.root,
            worktree.path(),
        )
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn read_only_environment_store_rejects_symlink_paths() {
    let host = Host::new();
    let _lifecycle = host.lifecycle();
    let alias = host._dir.path().join("environments-alias.db");
    std::os::unix::fs::symlink(&host.store, &alias).unwrap();
    assert!(EnvironmentStore::open_read_only(&alias).is_err());
}

#[test]
fn changing_only_activity_probes_keeps_components_running() {
    let host = Host::new();
    let worktree = tempfile::tempdir().unwrap();
    let text = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = 'echo provision >> "$MARKERS/db.provisions"'
destroy = 'echo destroy >> "$MARKERS/db.provisions"'
env = { MARKERS = "@MARKERS@" }
activity_probe = "false"
"#
    .replace("@MARKERS@", &host.markers.to_string_lossy());
    let first = snapshot(&text, "p", worktree.path(), None);
    let changed = snapshot(
        &text.replace("activity_probe = \"false\"", "activity_probe = \"true\""),
        "p",
        worktree.path(),
        None,
    );
    let mut lifecycle = host.lifecycle();
    let before = lifecycle
        .up(&first, worktree.path(), None, None, &options())
        .unwrap();
    let before_components = lifecycle.store.components(&before.env_id).unwrap();
    let after = lifecycle
        .up(&changed, worktree.path(), None, None, &options())
        .unwrap();
    assert_eq!(after.phase, EnvironmentPhase::Active);
    assert_eq!(after.profile_digest, changed.digest);
    assert_eq!(
        after.snapshot.components[0]
            .commands
            .activity_probe
            .as_deref(),
        Some("true")
    );
    let after_components = lifecycle.store.components(&after.env_id).unwrap();
    assert_eq!(before_components[0].identity, after_components[0].identity);
    assert_eq!(
        std::fs::read_to_string(host.markers.join("db.provisions")).unwrap(),
        "provision\n"
    );
    lifecycle.down(&after.env_id, None).unwrap();
}

#[test]
fn a_changed_profile_needs_reconfigure() {
    let host = Host::new();
    let text = r#"
schema = 1
[[profiles]]
name = "p"
[[profiles.components]]
name = "db"
runtime = "hooks"
provision = "true"
destroy = "true"
"#;
    let worktree = tempfile::tempdir().unwrap();
    let first = snapshot(text, "p", worktree.path(), None);
    let mut lifecycle = host.lifecycle();
    lifecycle
        .up(&first, worktree.path(), None, None, &options())
        .unwrap();
    let changed = snapshot(
        &text.replace("destroy = \"true\"", "destroy = \"true # v2\""),
        "p",
        worktree.path(),
        None,
    );
    match lifecycle.up(&changed, worktree.path(), None, None, &options()) {
        Err(error @ LifecycleError::ReconfigureRequired { .. }) => {
            assert_eq!(error.code(), "reconfigure_required")
        }
        other => panic!("{other:?}"),
    }
    let reconfigure = |recreate: &[&str]| UpOptions {
        wait: Duration::from_secs(2),
        reconfigure: true,
        recreate: recreate.iter().map(|c| c.to_string()).collect(),
    };
    // #1295: the changed component holds data, so destroying it needs it
    // named in --recreate.
    match lifecycle.up(&changed, worktree.path(), None, None, &reconfigure(&[])) {
        Err(error @ LifecycleError::RecreateRequired { .. }) => {
            assert_eq!(error.code(), "recreate_required")
        }
        other => panic!("{other:?}"),
    }
    let reconfigured = lifecycle
        .up(&changed, worktree.path(), None, None, &reconfigure(&["db"]))
        .unwrap();
    assert_eq!(reconfigured.profile_digest, changed.digest);
    lifecycle.down(&reconfigured.env_id, None).unwrap();
}

#[test]
fn a_live_operation_fences_destroy_resume_until_its_lock_is_released() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let text = std::fs::read_to_string(repo.path().join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", repo.path(), Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
        .unwrap();
    lifecycle
        .store
        .transition(
            &record.env_id,
            record.phase_generation,
            EnvironmentPhase::Destroying,
            "fixture interrupted destroy",
            "test",
            None,
        )
        .unwrap();
    let operation =
        crate::file_lock::try_acquire_environment_operation_lock(&host.root, &record.env_id)
            .unwrap();
    let before = host.active_leases(&record.env_id);
    let error = lifecycle.down(&record.env_id, None).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("lifecycle operation in progress"),
        "{error}"
    );
    assert_eq!(host.active_leases(&record.env_id), before);
    assert!(host.markers.join("db.provisioned").exists());
    assert_eq!(
        lifecycle.store.get(&record.env_id).unwrap().unwrap().phase,
        EnvironmentPhase::Destroying
    );
    drop(operation);
    assert_eq!(
        lifecycle.down(&record.env_id, None).unwrap().phase,
        EnvironmentPhase::Destroyed
    );
    assert_eq!(host.active_leases(&record.env_id), 0);
    assert!(!host.markers.join("db.provisioned").exists());
}

/// An `up` or a wake killed half-way leaves `starting` or `waking` behind.
/// While its operation lock is held destroy is refused; once it is gone the
/// environment is destroyed like any other, releasing what it held.
#[test]
fn a_dead_start_or_wake_can_be_destroyed_but_a_live_one_cannot() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let text = std::fs::read_to_string(repo.path().join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", repo.path(), Some(head));
    let mut lifecycle = host.lifecycle();
    for phase in ["starting", "waking"] {
        let id = lifecycle
            .up(&snapshot, repo.path(), Some(repo.path()), None, &options())
            .unwrap()
            .env_id;
        rusqlite::Connection::open(&host.store)
            .unwrap()
            .execute(
                "UPDATE environments SET phase = ?1 WHERE env_id = ?2",
                [phase, id.as_str()],
            )
            .unwrap();
        let operation =
            crate::file_lock::try_acquire_environment_operation_lock(&host.root, &id).unwrap();
        let error = lifecycle.down(&id, None).unwrap_err().to_string();
        assert!(error.contains("lifecycle operation in progress"), "{error}");
        assert_eq!(
            lifecycle.store.get(&id).unwrap().unwrap().phase.as_str(),
            phase
        );
        drop(operation);
        assert_eq!(
            lifecycle.down(&id, None).unwrap().phase,
            EnvironmentPhase::Destroyed,
            "{phase}"
        );
        assert_eq!(host.active_leases(&id), 0, "{phase}");
        assert!(!host.markers.join("db.provisioned").exists(), "{phase}");
    }
}

#[test]
fn destroy_refuses_a_replacement_repository_at_the_recorded_worktree_path() {
    let host = Host::new();
    let (repo, head) = repository(&host.markers, STACK);
    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("wt");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &linked.to_string_lossy(),
            &head,
        ],
    );
    let text = std::fs::read_to_string(linked.join(".aethyme/environments.toml")).unwrap();
    let snapshot = snapshot(&text, "backend", &linked, Some(head));
    let mut lifecycle = host.lifecycle();
    let record = lifecycle
        .up(&snapshot, &linked, Some(repo.path()), None, &options())
        .unwrap();
    let leases = host.active_leases(&record.env_id);
    let original = worktrees.path().join("original");
    std::fs::rename(&linked, &original).unwrap();
    std::fs::create_dir(&linked).unwrap();
    git(&linked, &["init", "-q", "-b", "main"]);
    std::fs::create_dir(linked.join("scripts")).unwrap();
    std::fs::write(
        linked.join("scripts/drop.sh"),
        "touch \"$MARKERS/replacement-hook-ran\"\n",
    )
    .unwrap();
    assert!(lifecycle.down(&record.env_id, None).is_err());
    assert!(!host.markers.join("replacement-hook-ran").exists());
    assert!(host.markers.join("db.provisioned").exists());
    assert_eq!(host.active_leases(&record.env_id), leases);
    assert_eq!(
        lifecycle.store.get(&record.env_id).unwrap().unwrap().phase,
        EnvironmentPhase::DestroyFailed
    );
    std::fs::remove_dir_all(&linked).unwrap();
    std::fs::rename(original, &linked).unwrap();
    assert_eq!(
        lifecycle.down(&record.env_id, None).unwrap().phase,
        EnvironmentPhase::Destroyed
    );
    assert_eq!(host.active_leases(&record.env_id), 0);
}

/// #1295 fixture: a database that counts its provisions, an api, and an
/// optional web app.
const VARIANTS: &str = r#"
schema = 1
[pools.envs]
limit = 2

[[profiles]]
name = "backend"
units = 1

[[profiles.components]]
name = "db"
runtime = "hooks"
env = { MARKERS = "@MARKERS@" }
provision = 'echo x >> "$MARKERS/db.provisions"'
destroy = "true"

[[profiles.components]]
name = "api"
runtime = "process"
depends_on = ["db"]
listen = true
env = { VERSION = "1" }
start = "exec sleep 300"
health = { command = "true", timeout_seconds = 5, interval_ms = 50 }

[[profiles.components]]
name = "web"
runtime = "process"
depends_on = ["api"]
listen = true
optional = true
start = "exec sleep 300"
health = { command = "true", timeout_seconds = 5, interval_ms = 50 }
"#;

fn variant(host: &Host, text: &str, worktree: &Path, select: &[&str]) -> CompiledEnvironment {
    let text = text.replace("@MARKERS@", &host.markers.to_string_lossy());
    let mut compiled = snapshot(&text, "backend", worktree, None);
    super::compile::select_components(
        &mut compiled,
        &select.iter().map(|c| c.to_string()).collect(),
    );
    compiled
}

fn provisions(host: &Host) -> usize {
    std::fs::read_to_string(host.markers.join("db.provisions"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}

fn reconfigure_options(recreate: &[&str]) -> UpOptions {
    UpOptions {
        wait: Duration::from_secs(5),
        reconfigure: true,
        recreate: recreate.iter().map(|c| c.to_string()).collect(),
    }
}

/// #1295 acceptance: a changed stateless component is replaced in place;
/// the database keeps its data (provisioned once) and the environment its
/// id and ports. Changing the database itself needs --recreate.
#[test]
fn reconfigure_in_place_keeps_the_data_of_unchanged_components() {
    let host = Host::new();
    let worktree = tempfile::tempdir().unwrap();
    let mut lifecycle = host.lifecycle();
    let first = variant(&host, VARIANTS, worktree.path(), &[]);
    let before = lifecycle
        .up(&first, worktree.path(), None, None, &options())
        .unwrap();
    let ports_before = std::fs::read(
        host.root
            .join(&before.env_id)
            .join("reservation.grant.json"),
    )
    .unwrap();
    assert_eq!(provisions(&host), 1);

    let changed = variant(
        &host,
        &VARIANTS.replace("VERSION = \"1\"", "VERSION = \"2\""),
        worktree.path(),
        &[],
    );
    let after = lifecycle
        .up(
            &changed,
            worktree.path(),
            None,
            None,
            &reconfigure_options(&[]),
        )
        .unwrap();
    assert_eq!(after.env_id, before.env_id);
    assert_eq!(after.phase, EnvironmentPhase::Active);
    assert_eq!(after.profile_digest, changed.digest);
    assert_eq!(provisions(&host), 1, "the database was not recreated");
    assert_eq!(
        std::fs::read(host.root.join(&after.env_id).join("reservation.grant.json")).unwrap(),
        ports_before,
        "same reservation, same ports"
    );
    let notes = lifecycle.store.transitions(&after.env_id, 50).unwrap();
    assert!(
        notes.iter().any(|t| t.reason == "reconfigured"
            && t.detail
                .as_ref()
                .is_some_and(|d| d["strategy"] == "in_place")),
        "{notes:?}"
    );

    let new_db = variant(
        &host,
        &VARIANTS.replace("echo x >>", "echo y >>"),
        worktree.path(),
        &[],
    );
    match lifecycle.up(
        &new_db,
        worktree.path(),
        None,
        None,
        &reconfigure_options(&[]),
    ) {
        Err(LifecycleError::RecreateRequired { components, .. }) => {
            assert_eq!(components, vec!["db".to_string()])
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(provisions(&host), 1, "a refusal destroys nothing");
    lifecycle
        .up(
            &new_db,
            worktree.path(),
            None,
            None,
            &reconfigure_options(&["db"]),
        )
        .unwrap();
    assert_eq!(provisions(&host), 2, "confirmed: recreated");
    lifecycle.down(&after.env_id, None).unwrap();
}

/// #1295: selecting an optional component only adds it: no --reconfigure,
/// the database untouched, its port reserved from the start.
#[test]
fn selecting_an_optional_component_adds_it_in_place() {
    let host = Host::new();
    let worktree = tempfile::tempdir().unwrap();
    let mut lifecycle = host.lifecycle();
    let without = variant(&host, VARIANTS, worktree.path(), &[]);
    assert!(!without.components.iter().any(|c| c.name == "web"));
    let before = lifecycle
        .up(&without, worktree.path(), None, None, &options())
        .unwrap();
    let with = variant(&host, VARIANTS, worktree.path(), &["web"]);
    let after = lifecycle
        .up(&with, worktree.path(), None, None, &options())
        .unwrap();
    assert_eq!(after.env_id, before.env_id);
    assert_eq!(after.phase, EnvironmentPhase::Active);
    assert_eq!(provisions(&host), 1);
    let web = lifecycle
        .store
        .components(&after.env_id)
        .unwrap()
        .into_iter()
        .find(|c| c.component == "web")
        .expect("web was added");
    assert_eq!(web.phase, ManagedServicePhase::Running);
    lifecycle.down(&after.env_id, None).unwrap();
}
