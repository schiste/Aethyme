//! What a preparation leaves behind when the disk or the host databases change
//! under it, between its checks and its steps.

use super::*;

/// A session whose one shared step records that it ran.
struct Prepared {
    _repository: tempfile::TempDir,
    storage: crate::test_storage::TestStorage,
    broker: Broker,
    session_id: i64,
    worktree: PathBuf,
}

impl Prepared {
    fn new() -> Self {
        let repository = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(repository.path())
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(
            repository.path().join(PREPARATION_CONFIG_RELPATH),
            "schema_version = 1\n\
             [[steps]]\n\
             name = \"deps\"\n\
             command = [\"/bin/sh\", \"-c\", \"touch step-ran && mkdir -p vendor\"]\n\
             outputs = [\"vendor/\"]\n\
             cache = \"repository_shared\"\n",
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "fixture"]);

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker.start_worktree("prepare failure", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let config = load_config(&worktree).unwrap().expect("declared steps");
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&[], Some(&config));
        crate::broker::gate_trust::record_trust_for_host_state(
            repository.path(),
            &storage.options().host_state_dir.unwrap(),
            &[policy.policy_sha256.as_str()],
            "prepare failure fixture",
        )
        .unwrap();
        Self {
            _repository: repository,
            storage,
            broker,
            session_id: session.id,
            worktree,
        }
    }

    fn prepare(&mut self) -> Result<PreparationReport, BrokerOpError> {
        self.broker
            .prepare_session(self.session_id, false, Duration::from_secs(5))
    }

    /// Run `change` on this thread just before the step is dispatched.
    fn prepare_changing(
        &mut self,
        change: impl FnMut() + 'static,
    ) -> Result<PreparationReport, BrokerOpError> {
        before_step_test_hook::set(Box::new(change));
        let result = self.prepare();
        before_step_test_hook::clear();
        result
    }

    fn record(&self) -> PreparationRecord {
        read_record(&record_path(self.broker.main_root(), self.session_id))
            .unwrap()
            .expect("a preparation record")
    }
}

/// The cache root checked before the wait is not the one there at dispatch.
#[test]
fn a_cache_root_replaced_before_a_step_is_dispatched_runs_no_command() {
    let mut fixture = Prepared::new();
    let root = fixture
        .storage
        .options()
        .preparation_cache_root
        .expect("the fixture names its cache root");

    let error = fixture
        .prepare_changing({
            let root = root.clone();
            move || {
                std::fs::rename(&root, root.with_extension("moved")).unwrap();
                std::fs::create_dir(&root).unwrap();
            }
        })
        .unwrap_err()
        .to_string();

    assert!(error.contains("preparation-cache root"), "{error}");
    assert!(!fixture.worktree.join("step-ran").exists(), "the step ran");
    let record = fixture.record();
    assert_eq!(record.state, PreparationState::Failed);
    assert_eq!(record.failed_step.as_deref(), Some("deps"));
}

/// Every step finished; a lock on the lease database at release must not turn
/// that into a failure.
#[test]
fn a_locked_lease_database_at_release_does_not_discard_a_finished_preparation() {
    let mut fixture = Prepared::new();
    let database = fixture
        .broker
        .storage_context()
        .host_resource_db_path
        .clone()
        .expect("a shared step uses the host resource database");
    let held = std::rc::Rc::new(std::cell::RefCell::new(None));

    let report = fixture
        .prepare_changing({
            let held = held.clone();
            move || {
                let connection = rusqlite::Connection::open(&database).unwrap();
                connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
                *held.borrow_mut() = Some(connection);
            }
        })
        .unwrap();

    assert!(held.borrow().is_some(), "the lock was taken");
    drop(held.borrow_mut().take());
    assert_eq!(report.state, PreparationState::Current);
    assert!(fixture.worktree.join("step-ran").is_file());
    assert_eq!(fixture.record().state, PreparationState::Current);
}
