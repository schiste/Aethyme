//! Explicit, repository-bound GC planning. Nothing applies a cleanup plan.

use super::job_protocol::{self as wire, Error, ErrorCode, Method, Reply, Status};
use super::jobs::{JobCompletion, JobError, JobOperation, JobRequest, JobStore};
use super::transport::{DirectoryIdentity, RuntimeDirectory, Server, owner};
use crate::Broker;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod context_identity;
mod context_record;
mod errors;
mod handling;
mod opening;
mod private_files;
mod refusal;
mod repository;
mod running;
mod selection;

use context_identity::context_identity_decision;
use context_record::context_digest;
use context_record::live_context_volumes;
use context_record::read_context_volumes;
use context_record::write_context_volumes;
use errors::bounded;
use errors::error;
use errors::job_error;
use errors::other;
use private_files::identity;
use private_files::named_private_file;
use private_files::private_file;
use selection::now_ms;
use selection::plan;
pub(crate) use selection::selected_repository_identity;

const DATABASE: &str = "broker-service-jobs.sqlite";

const CONTEXT: &str = "broker-service-jobs-context.json";

const CONTEXT_VOLUMES: &str = "broker-service-jobs-context-volumes.json";

const MAX_JOB_MS: i64 = 30 * 60 * 1000;

const MAX_OUTSTANDING: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Repository {
    root: PathBuf,
    common_dir: PathBuf,
    broker_database: PathBuf,
    uuid: String,
    root_identity: FileIdentity,
    common_identity: FileIdentity,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    schema_version: u32,
    directory: DirectoryIdentity,
    repository: Repository,
    database: FileIdentity,
    worker_generation: String,
}

/// Stable volume UUIDs of the objects a [`Context`] names, bound to the exact
/// context bytes they were observed with. Kept beside the context instead of
/// in it: the context refuses unknown fields, so an older binary would fail to
/// start on a context that carried them, while it ignores this file. A context
/// rewritten by an older binary no longer matches `context_sha256`, so its
/// stale UUIDs are never applied to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextVolumes {
    schema_version: u32,
    context_sha256: String,
    /// The runtime directory; its singleton lock and job database are files
    /// directly inside it, so they share its volume.
    runtime: Option<[u8; 16]>,
    root: Option<[u8; 16]>,
    common: Option<[u8; 16]>,
}

/// The context's saved device numbers differ from the live ones, and the
/// volume UUIDs recorded with that exact context name the live volumes.
pub(crate) const SERVICE_CONTEXT_REPROOF_VOLUME_UUID: &str = "volume_uuid";

/// Prefix of the reported reason when a saved context names other volumes
/// than the live objects, or cannot prove that it names the same ones.
pub(crate) const SERVICE_CONTEXT_VOLUME_REFUSED: &str = "service_context_volume_refused";

/// Prefix of the reported reason when a saved context names other objects:
/// a path, the repository UUID or an inode differs, or the context itself is
/// malformed. No volume evidence can change these.
pub(crate) const SERVICE_CONTEXT_IDENTITY_REFUSED: &str = "service_context_identity_refused";

/// Why a saved context was refused: the reported prefix names the class
/// (volume evidence, or the objects themselves), `condition` the check.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ContextRefusal {
    prefix: &'static str,
    condition: String,
}

/// What an operator can do about a context refused for good.
const REVIEW_HINT: &str = "review and remove broker-service-jobs-context.json and \
     broker-service-jobs.sqlite in the service directory to start fresh";

type Planner =
    dyn Fn(&Repository, &JobOperation, Instant) -> Result<serde_json::Value, String> + Send + Sync;

pub(crate) struct JobRuntime {
    directory: RuntimeDirectory,
    database: FileIdentity,
    repository: Repository,
    repository_key: String,
    generation: String,
    store: Mutex<JobStore>,
    planner: Arc<Planner>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{jobs::JobState, transport};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;

    struct Fixture {
        _owner: tempfile::TempDir,
        root: PathBuf,
        repository: PathBuf,
        runtime: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let owner = tempfile::Builder::new()
                .prefix("sj")
                .tempdir_in("/tmp")
                .unwrap();
            let root = owner.path().canonicalize().unwrap();
            let repository = root.join("repo");
            let runtime = root.join("run");
            fs::create_dir(&repository).unwrap();
            fs::create_dir(&runtime).unwrap();
            fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
            for args in [
                vec!["init", "-q", "-b", "main"],
                vec![
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "fixture",
                ],
            ] {
                let mut git = Command::new("git");
                for (name, _) in std::env::vars_os()
                    .filter(|(name, _)| name.to_string_lossy().starts_with("GIT_"))
                {
                    git.env_remove(name);
                }
                let output = git
                    .args(args)
                    .current_dir(&repository)
                    .env("HOME", &root)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            let preparation = root.join("prepare");
            fs::create_dir(&preparation).unwrap();
            let state = root.join("state");
            let options = crate::BrokerOpenOptions::default()
                .with_host_state_dir(&state)
                .with_host_cache_dir(root.join("cache"))
                .with_preparation_cache_root(preparation)
                .with_worktree_root(root.join("worktrees"))
                .with_host_operation_database(state.join("operations.db"))
                .with_collaboration_state(state.join("collaboration"));
            let mut broker = Broker::open_with_options(&repository, options).unwrap();
            broker.start_worktree("service fixture", None).unwrap();
            drop(broker);
            Self {
                _owner: owner,
                root,
                repository,
                runtime,
            }
        }
        fn open(&self, planner: Arc<Planner>) -> (Server, Arc<JobRuntime>) {
            let server = Server::bind(&self.runtime).unwrap();
            let jobs = JobRuntime::open_with_planner(&server, &self.repository, planner).unwrap();
            (server, jobs)
        }
    }
    fn operation() -> JobOperation {
        JobOperation::GcPlan {
            include_active_gate_cache: false,
            full_scan: false,
        }
    }
    fn submit(jobs: &JobRuntime, key: &str, deadline: i64) -> (i64, bool) {
        match jobs
            .handle(&Method::Submit {
                idempotency_key: key.into(),
                operation: operation(),
                deadline_ms: deadline,
            })
            .unwrap()
        {
            Reply::Submitted { job, joined } => (job.id, joined),
            _ => panic!("unexpected submit reply"),
        }
    }
    fn status(jobs: &JobRuntime, job_id: i64) -> Status {
        match jobs.handle(&Method::Status { job_id }).unwrap() {
            Reply::Status { job } => job,
            _ => panic!("unexpected status reply"),
        }
    }
    fn wait_terminal(jobs: &JobRuntime, job_id: i64) -> Status {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let job = status(jobs, job_id);
            if matches!(
                job.state,
                JobState::Succeeded | JobState::Failed | JobState::Cancelled
            ) {
                return job;
            }
            assert!(Instant::now() < deadline, "job did not finish: {job:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }
    struct Running {
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<io::Result<()>>>,
    }
    impl Running {
        fn start(server: Server, jobs: Arc<JobRuntime>) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            Self {
                stop,
                thread: Some(thread::spawn(move || {
                    server.serve_jobs_until(&thread_stop, jobs)
                })),
            }
        }
    }
    impl Drop for Running {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.thread.take().unwrap().join().unwrap().unwrap();
        }
    }

    #[test]
    fn slow_shared_job_preserves_health_and_cancellation_acknowledges_only_after_work() {
        let fixture = Fixture::new();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (server, jobs) = fixture.open(Arc::new(move |_, _, _| {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({"large": "é".repeat(10000)}))
        }));
        let deadline = now_ms().unwrap() + 60000;
        let (job_id, joined) = submit(&jobs, "first", deadline);
        assert!(!joined);
        let running = Running::start(server, jobs.clone());
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(submit(&jobs, "second", deadline), (job_id, true));
        assert!(transport::ping(&fixture.runtime).unwrap().result.is_ok());
        // A client can disappear without cancelling the shared request.
        let lookup = transport::job_request(
            &fixture.runtime,
            Method::Lookup {
                idempotency_key: "first".into(),
            },
        )
        .unwrap();
        assert!(
            matches!(lookup.result.unwrap(), Reply::Lookup { job: Some(job) } if job.id == job_id)
        );
        jobs.handle(&Method::Cancel { job_id }).unwrap();
        let pending = status(&jobs, job_id);
        assert_eq!(pending.state, JobState::Running);
        assert!(pending.cancellation_requested);
        assert!(pending.completion.is_none());
        release_tx.send(()).unwrap();
        assert_eq!(wait_terminal(&jobs, job_id).state, JobState::Cancelled);
        drop(running);
        // Runtime clones retain the permanent singleton lock after socket drain.
        assert!(Server::bind(&fixture.runtime).is_err());
        drop(jobs);
        drop(Server::bind(&fixture.runtime).unwrap());
    }

    #[test]
    fn queued_cancel_prevents_dispatch_and_panicking_job_does_not_wedge_next_job() {
        let fixture = Fixture::new();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        let (server, jobs) = fixture.open(Arc::new(move |_, _, _| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("injected planner failure");
            }
            Ok(serde_json::json!({"planned": true}))
        }));
        let deadline = now_ms().unwrap() + 60000;
        let (cancelled, _) = submit(&jobs, "cancelled", deadline);
        jobs.handle(&Method::Cancel { job_id: cancelled }).unwrap();
        let (failed, _) = submit(&jobs, "failed", deadline);
        let running = Running::start(server, jobs.clone());
        assert_eq!(wait_terminal(&jobs, failed).state, JobState::Failed);
        let (success, _) = submit(&jobs, "success", deadline);
        assert_eq!(wait_terminal(&jobs, success).state, JobState::Succeeded);
        assert_eq!(status(&jobs, cancelled).state, JobState::Cancelled);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(transport::ping(&fixture.runtime).unwrap().result.is_ok());
        let chunk = jobs
            .handle(&Method::ResultChunk {
                job_id: success,
                offset: 0,
            })
            .unwrap();
        assert!(
            matches!(chunk, Reply::ResultChunk { complete: true, data, .. } if data == "{\"planned\":true}")
        );
        drop(running);
    }

    #[test]
    fn restart_fences_previous_generation_without_retrying_interrupted_work() {
        let fixture = Fixture::new();
        let planner: Arc<Planner> = Arc::new(|_, _, _| Ok(serde_json::json!({})));
        let (server, jobs) = fixture.open(planner.clone());
        let deadline = now_ms().unwrap() + 60000;
        let (job_id, _) = submit(&jobs, "lost-reply", deadline);
        let claim = jobs
            .store()
            .unwrap()
            .claim_next(&jobs.generation, now_ms().unwrap())
            .unwrap()
            .unwrap();
        drop(jobs);
        drop(server);
        let (server, recovered) = fixture.open(planner);
        assert_eq!(status(&recovered, job_id).state, JobState::Interrupted);
        assert_eq!(submit(&recovered, "lost-reply", deadline), (job_id, true));
        assert_eq!(
            submit(&recovered, "join-interrupted", deadline),
            (job_id, true)
        );
        let mut store = recovered.store().unwrap();
        assert!(matches!(
            store.complete(&claim, &JobCompletion::Cancelled, now_ms().unwrap()),
            Err(JobError::ClaimLost(_))
        ));
        assert!(
            store
                .claim_next(&recovered.generation, now_ms().unwrap())
                .unwrap()
                .is_none()
        );
        drop(store);
        drop(server);
    }

    #[test]
    fn service_database_lock_child_helper() {
        let Some(path) = std::env::var_os("AETHYME_SERVICE_LOCK_TEST_DATABASE") else {
            return;
        };
        let connection = rusqlite::Connection::open(path).unwrap();
        connection.busy_timeout(Duration::from_millis(100)).unwrap();
        match connection.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; ROLLBACK;")
        {
            Ok(()) => std::process::exit(23),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::DatabaseBusy =>
            {
                std::process::exit(24)
            }
            Err(error) => panic!("unexpected lock probe error: {error}"),
        }
    }

    #[test]
    fn status_identity_checks_preserve_live_sqlite_locks() {
        let fixture = Fixture::new();
        let (_server, jobs) = fixture.open(Arc::new(|_, _, _| Ok(serde_json::json!({}))));
        // Hold a real SQLite read snapshot, rather than assuming an idle
        // connection still owns a lock after its last statement completed.
        jobs.store()
            .unwrap()
            .begin_read_snapshot_for_test()
            .unwrap();
        let probe = |phase| {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "service::job_runtime::tests::service_database_lock_child_helper",
                ])
                .env(
                    "AETHYME_SERVICE_LOCK_TEST_DATABASE",
                    fixture.runtime.join(DATABASE),
                )
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(24),
                "a separate process acquired a live database's exclusive lock {phase}: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        };
        probe("before identity check");
        jobs.handle(&Method::Lookup {
            idempotency_key: "missing".into(),
        })
        .unwrap();
        probe("after identity check");
    }

    #[test]
    fn uuid_does_not_authorize_a_foreign_binding_or_incomplete_bootstrap() {
        let fixture = Fixture::new();
        let server = Server::bind(&fixture.runtime).unwrap();
        let database = crate::broker_db_path(&fixture.repository).unwrap();
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "UPDATE repository_worktree_binding SET repository_key = 'foreign-owner'",
                [],
            )
            .unwrap();
        drop(connection);
        let planner: Arc<Planner> = Arc::new(|_, _, _| panic!("refused startup must not plan"));
        assert!(
            JobRuntime::open_with_planner(&server, &fixture.repository, planner.clone()).is_err()
        );
        assert!(!fixture.runtime.join(DATABASE).exists());
        assert!(!fixture.runtime.join(CONTEXT).exists());
        drop(server);

        let fresh = Fixture::new();
        let server = Server::bind(&fresh.runtime).unwrap();
        let orphan = fresh.runtime.join(DATABASE);
        fs::write(&orphan, b"preserved incomplete bootstrap").unwrap();
        fs::set_permissions(&orphan, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(JobRuntime::open_with_planner(&server, &fresh.repository, planner).is_err());
        assert_eq!(
            fs::read(&orphan).unwrap(),
            b"preserved incomplete bootstrap"
        );
        assert!(!fresh.runtime.join(CONTEXT).exists());
    }

    #[test]
    fn replaced_lock_or_database_and_foreign_repository_preserve_context_and_rows() {
        let fixture = Fixture::new();
        let planner: Arc<Planner> = Arc::new(|_, _, _| Ok(serde_json::json!({})));
        let (server, jobs) = fixture.open(planner.clone());
        let (job_id, _) = submit(&jobs, "preserve", now_ms().unwrap() + 60000);
        let context = fs::read(fixture.runtime.join(CONTEXT)).unwrap();
        // Renaming leaves the old held descriptor and a different named inode.
        let lock = fixture.runtime.join("broker-service.lock");
        fs::rename(&lock, fixture.root.join("held-lock")).unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&lock)
            .unwrap();
        assert!(jobs.handle(&Method::Status { job_id }).is_err());
        drop(jobs);
        drop(server);
        let replacement_server = Server::bind(&fixture.runtime).unwrap();
        assert!(
            JobRuntime::open_with_planner(
                &replacement_server,
                &fixture.repository,
                planner.clone()
            )
            .is_err()
        );
        assert_eq!(fs::read(fixture.runtime.join(CONTEXT)).unwrap(), context);
        drop(replacement_server);
        fs::remove_file(&lock).unwrap();
        fs::rename(fixture.root.join("held-lock"), &lock).unwrap();
        let server = Server::bind(&fixture.runtime).unwrap();
        let other = Fixture::new();
        assert!(
            JobRuntime::open_with_planner(&server, &other.repository, planner.clone()).is_err()
        );
        assert_eq!(fs::read(fixture.runtime.join(CONTEXT)).unwrap(), context);
        let database = fixture.runtime.join(DATABASE);
        fs::rename(&database, fixture.root.join("original.sqlite")).unwrap();
        symlink(fixture.root.join("original.sqlite"), &database).unwrap();
        assert!(
            JobRuntime::open_with_planner(&server, &fixture.repository, planner.clone()).is_err()
        );
        fs::remove_file(&database).unwrap();
        fs::write(&database, b"replacement bytes").unwrap();
        fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(JobRuntime::open_with_planner(&server, &fixture.repository, planner).is_err());
        assert_eq!(fs::read(&database).unwrap(), b"replacement bytes");
        assert_eq!(fs::read(fixture.runtime.join(CONTEXT)).unwrap(), context);
    }

    const RUNTIME_VOLUME: [u8; 16] = [0x71; 16];
    const REPOSITORY_VOLUME: [u8; 16] = [0x72; 16];

    /// A context saved while the runtime directory had slot 45 and the
    /// repository slot 46.
    fn saved_context() -> Context {
        Context {
            schema_version: 1,
            directory: DirectoryIdentity {
                device: 45,
                inode: 100,
                lock_device: 45,
                lock_inode: 101,
            },
            repository: Repository {
                root: PathBuf::from("/synthetic/repository"),
                common_dir: PathBuf::from("/synthetic/repository/.git"),
                broker_database: PathBuf::from("/synthetic/state/broker.db"),
                uuid: "00000000-0000-4000-8000-000000000001".into(),
                root_identity: FileIdentity {
                    device: 46,
                    inode: 200,
                },
                common_identity: FileIdentity {
                    device: 46,
                    inode: 201,
                },
            },
            database: FileIdentity {
                device: 45,
                inode: 102,
            },
            worker_generation: "a".repeat(32),
        }
    }

    fn recorded_volumes() -> ContextVolumes {
        ContextVolumes {
            schema_version: 1,
            context_sha256: "b".repeat(64),
            runtime: Some(RUNTIME_VOLUME),
            root: Some(REPOSITORY_VOLUME),
            common: Some(REPOSITORY_VOLUME),
        }
    }

    /// The same objects after a remount renumbered every device.
    fn renumbered_live() -> (DirectoryIdentity, Repository, FileIdentity) {
        let saved = saved_context();
        let mut directory = saved.directory;
        directory.device += 10;
        directory.lock_device += 10;
        let mut repository = saved.repository;
        repository.root_identity.device += 10;
        repository.common_identity.device += 10;
        let mut database = saved.database;
        database.device += 10;
        (directory, repository, database)
    }

    fn decide_with(
        saved: &Context,
        saved_volumes: Option<&ContextVolumes>,
        live: &(DirectoryIdentity, Repository, FileIdentity),
        live_volumes: &ContextVolumes,
    ) -> Result<Option<&'static str>, String> {
        context_identity_decision(saved, saved_volumes, live.0, &live.1, live.2, live_volumes)
            .map_err(|refusal| format!("{}: {}", refusal.prefix, refusal.condition))
    }

    fn decide(
        saved_volumes: Option<&ContextVolumes>,
        live: &(DirectoryIdentity, Repository, FileIdentity),
        live_volumes: &ContextVolumes,
    ) -> Result<Option<&'static str>, String> {
        decide_with(&saved_context(), saved_volumes, live, live_volumes)
    }

    fn volume(condition: &str) -> String {
        format!("{SERVICE_CONTEXT_VOLUME_REFUSED}: {condition}")
    }

    fn identity_refusal(condition: &str) -> String {
        format!("{SERVICE_CONTEXT_IDENTITY_REFUSED}: {condition}")
    }

    #[test]
    fn a_renumbered_context_is_proved_by_the_volume_uuids_recorded_with_it() {
        let volumes = recorded_volumes();
        assert_eq!(
            decide(Some(&volumes), &renumbered_live(), &volumes),
            Ok(Some(SERVICE_CONTEXT_REPROOF_VOLUME_UUID))
        );
        // Unchanged devices keep the historical exact rule, with or without
        // recorded or live UUIDs.
        let saved = saved_context();
        let exact = (saved.directory, saved.repository, saved.database);
        let unknown = ContextVolumes {
            runtime: None,
            root: None,
            common: None,
            ..recorded_volumes()
        };
        assert_eq!(decide(Some(&volumes), &exact, &volumes), Ok(None));
        assert_eq!(decide(None, &exact, &volumes), Ok(None));
        assert_eq!(decide(None, &exact, &unknown), Ok(None));
        assert_eq!(decide(Some(&volumes), &exact, &unknown), Ok(None));
    }

    /// Each condition is necessary: breaking any one refuses with its own reason.
    #[test]
    fn every_condition_of_the_context_reproof_is_required() {
        let volumes = recorded_volumes();
        let refusal = |live: &(DirectoryIdentity, Repository, FileIdentity),
                       saved_volumes: Option<&ContextVolumes>,
                       live_volumes: &ContextVolumes| {
            decide(saved_volumes, live, live_volumes).unwrap_err()
        };

        // Legacy context (or a failed sidecar write): no UUIDs are recorded
        // with it. The refusal is permanent, so it says what to review.
        let legacy = refusal(&renumbered_live(), None, &volumes);
        assert_eq!(
            legacy,
            volume(&format!(
                "the runtime directory: the device differs and no volume UUIDs are recorded \
                 for this context; {REVIEW_HINT}"
            ))
        );
        // Unknown platform: no live UUIDs.
        let unknown = ContextVolumes {
            runtime: None,
            root: None,
            common: None,
            ..recorded_volumes()
        };
        assert_eq!(
            refusal(&renumbered_live(), Some(&volumes), &unknown),
            volume("the runtime directory: the device differs and the live volume UUID is unknown")
        );
        // Each volume group needs its own recorded UUID to match.
        for (field, object) in [
            ("runtime", "the runtime directory"),
            ("root", "the repository root"),
            ("common", "the common Git directory"),
        ] {
            let mut other = recorded_volumes();
            match field {
                "runtime" => other.runtime = Some([0x11; 16]),
                "root" => other.root = Some([0x11; 16]),
                _ => other.common = Some([0x11; 16]),
            }
            assert_eq!(
                refusal(&renumbered_live(), Some(&volumes), &other),
                volume(&format!(
                    "{object}: the device differs and its recorded volume UUID names another volume"
                ))
            );
            let mut missing = recorded_volumes();
            match field {
                "runtime" => missing.runtime = None,
                "root" => missing.root = None,
                _ => missing.common = None,
            }
            assert!(
                refusal(&renumbered_live(), Some(&missing), &volumes).starts_with(&volume(
                    &format!("{object}: the device differs and no volume UUIDs are recorded")
                )),
                "{object}"
            );
        }
        // Equal devices but a recorded UUID naming another volume.
        let saved = saved_context();
        let exact = (saved.directory, saved.repository, saved.database);
        let mut other = recorded_volumes();
        other.runtime = Some([0x11; 16]);
        assert_eq!(
            refusal(&exact, Some(&volumes), &other),
            volume(&format!(
                "the runtime directory: the device matches but the recorded volume UUID names \
                 another volume; {REVIEW_HINT}"
            ))
        );

        // Every inode must still match.
        type Change = fn(&mut (DirectoryIdentity, Repository, FileIdentity));
        let inode_changes: [(&str, Change); 5] = [
            (
                "the runtime directory, singleton lock or job database inode differs",
                |live| live.0.inode += 1,
            ),
            (
                "the runtime directory, singleton lock or job database inode differs",
                |live| live.0.lock_inode += 1,
            ),
            (
                "the runtime directory, singleton lock or job database inode differs",
                |live| live.2.inode += 1,
            ),
            (
                "the repository root or common Git directory inode differs",
                |live| live.1.root_identity.inode += 1,
            ),
            (
                "the repository root or common Git directory inode differs",
                |live| live.1.common_identity.inode += 1,
            ),
        ];
        for (expected, change) in inode_changes {
            let mut live = renumbered_live();
            change(&mut live);
            assert_eq!(
                refusal(&live, Some(&volumes), &volumes),
                identity_refusal(expected)
            );
        }
        // Paths and the repository UUID must still match.
        let path_changes: [Change; 4] = [
            |live| live.1.root.push("other"),
            |live| live.1.common_dir.push("other"),
            |live| live.1.broker_database.push("other"),
            |live| live.1.uuid.push('0'),
        ];
        for change in path_changes {
            let mut live = renumbered_live();
            change(&mut live);
            assert_eq!(
                refusal(&live, Some(&volumes), &volumes),
                identity_refusal(
                    "the repository root, common directory, broker database path or repository UUID differs"
                )
            );
        }
        // One runtime UUID covers the lock and database only while they
        // share the directory's device.
        let split_refusal = volume(
            "the runtime directory, singleton lock and job database do not share one device",
        );
        // Live side: the database reports another device than the directory.
        let mut split = renumbered_live();
        split.2.device += 1;
        assert_eq!(refusal(&split, Some(&volumes), &volumes), split_refusal);
        // Saved side: the context saved the lock under another device.
        let mut split_saved = saved_context();
        split_saved.directory.lock_device -= 1;
        let mut live = renumbered_live();
        live.0.lock_device = live.0.device;
        assert_eq!(
            decide_with(&split_saved, Some(&volumes), &live, &volumes).unwrap_err(),
            split_refusal
        );
    }

    /// The sidecar applies only to the exact context bytes it was written
    /// with, and only in the schema this binary knows.
    #[test]
    fn recorded_volumes_bind_to_their_schema_and_exact_context_bytes() {
        use std::os::unix::fs::OpenOptionsExt;
        let directory = tempfile::tempdir().unwrap();
        let context = b"{\"synthetic\":\"context\"}";
        let write = |volumes: &ContextVolumes| {
            let path = directory.path().join(CONTEXT_VOLUMES);
            let _ = fs::remove_file(&path);
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap()
                .write_all(&serde_json::to_vec(volumes).unwrap())
                .unwrap();
        };
        let bound = ContextVolumes {
            context_sha256: context_digest(context),
            ..recorded_volumes()
        };
        assert_eq!(read_context_volumes(directory.path(), context), None);
        write(&bound);
        assert_eq!(
            read_context_volumes(directory.path(), context),
            Some(bound.clone())
        );
        assert_eq!(
            read_context_volumes(directory.path(), b"{\"another\":\"context\"}"),
            None
        );
        write(&ContextVolumes {
            schema_version: 2,
            ..bound
        });
        assert_eq!(read_context_volumes(directory.path(), context), None);
    }

    /// Rewrite the saved context as if every device had been renumbered,
    /// optionally re-binding the recorded volume UUIDs to the new bytes (as
    /// a context saved with them before the remount would be).
    fn renumber_saved_context(runtime: &Path, rebind_volumes: bool) {
        let context_path = runtime.join(CONTEXT);
        let mut context: serde_json::Value =
            serde_json::from_slice(&fs::read(&context_path).unwrap()).unwrap();
        for pointer in [
            "/directory/device",
            "/directory/lock_device",
            "/repository/root_identity/device",
            "/repository/common_identity/device",
            "/database/device",
        ] {
            let value = context.pointer_mut(pointer).unwrap();
            *value = serde_json::json!(value.as_u64().unwrap().wrapping_add(7));
        }
        let bytes = serde_json::to_vec(&context).unwrap();
        fs::write(&context_path, &bytes).unwrap();
        if rebind_volumes {
            let volumes_path = runtime.join(CONTEXT_VOLUMES);
            let mut volumes: ContextVolumes =
                serde_json::from_slice(&fs::read(&volumes_path).unwrap()).unwrap();
            volumes.context_sha256 = context_digest(&bytes);
            fs::write(&volumes_path, serde_json::to_vec(&volumes).unwrap()).unwrap();
        }
    }

    /// End to end: the service records the volume UUIDs beside its context
    /// where the platform has them, and reopens after a renumber of every
    /// device only through them. A legacy context (no UUIDs bound to its
    /// bytes) keeps refusing with its own reason, and the context is left
    /// untouched by a refusal.
    #[test]
    fn a_service_context_survives_a_device_renumber_only_through_recorded_volume_uuids() {
        let fixture = Fixture::new();
        let planner: Arc<Planner> = Arc::new(|_, _, _| Ok(serde_json::json!({})));
        let (server, jobs) = fixture.open(planner.clone());
        drop(jobs);
        drop(server);
        let volumes_path = fixture.runtime.join(CONTEXT_VOLUMES);
        assert_eq!(volumes_path.exists(), cfg!(target_os = "macos"));

        if cfg!(target_os = "macos") {
            renumber_saved_context(&fixture.runtime, true);
            let server = Server::bind(&fixture.runtime).unwrap();
            let jobs = JobRuntime::open_with_planner(&server, &fixture.repository, planner.clone())
                .expect("recorded volume UUIDs prove the renumbered context");
            drop(jobs);
            drop(server);
            // The reopened service saved the live devices again.
            let server = Server::bind(&fixture.runtime).unwrap();
            drop(
                JobRuntime::open_with_planner(&server, &fixture.repository, planner.clone())
                    .unwrap(),
            );
            drop(server);
        }

        // Legacy: the UUIDs (if any) no longer match the context bytes.
        renumber_saved_context(&fixture.runtime, false);
        let context = fs::read(fixture.runtime.join(CONTEXT)).unwrap();
        let server = Server::bind(&fixture.runtime).unwrap();
        let error = match JobRuntime::open_with_planner(&server, &fixture.repository, planner) {
            Ok(_) => panic!("a legacy renumbered context must be refused"),
            Err(error) => error.to_string(),
        };
        let expected = if cfg!(target_os = "macos") {
            "the device differs and no volume UUIDs are recorded for this context"
        } else {
            "the device differs and the live volume UUID is unknown"
        };
        assert!(
            error.starts_with("service job context identity changed")
                && error.contains(SERVICE_CONTEXT_VOLUME_REFUSED)
                && error.contains(expected),
            "{error}"
        );
        assert_eq!(fs::read(fixture.runtime.join(CONTEXT)).unwrap(), context);
    }
}
