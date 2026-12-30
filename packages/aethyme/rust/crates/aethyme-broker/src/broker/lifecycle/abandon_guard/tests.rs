//! `finish close --abandon` waits for the session's own submission and gates.

use super::*;

struct Fixture {
    _owner: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    session: i64,
}

impl Fixture {
    fn new() -> Self {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir(&root).unwrap();
        for args in [
            ["init", "-q", "-b", "main"].as_slice(),
            &["commit", "-q", "--allow-empty", "-m", "fixture"],
        ] {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker.start_worktree("abandoned", None).unwrap().id;
        Self {
            _owner: owner,
            _storage: storage,
            broker,
            session,
        }
    }

    fn assert_refused(&mut self, running: &str) {
        let error = self
            .broker
            .close_abandoning_unpushed(self.session, "not needed")
            .unwrap_err();
        assert!(error.to_string().contains(running), "{error}");
        assert_eq!(
            crate::exit_status::for_broker_error(&error),
            crate::exit_status::REFUSED
        );
        assert!(!self.closed());
    }

    fn closed(&self) -> bool {
        let session = self.broker.store_ref().session(self.session).unwrap();
        session.status.is_closed()
    }

    fn close(&mut self) {
        self.broker
            .close_abandoning_unpushed(self.session, "not needed")
            .unwrap();
        assert!(self.closed());
    }
}

#[test]
fn an_abandoning_close_waits_for_a_running_submission() {
    let mut fixture = Fixture::new();
    let root = fixture.broker.main_root_path();
    let submit =
        crate::file_lock::ExclusiveFileLock::for_submission(&root, fixture.session).unwrap();
    fixture.assert_refused("a submission is still running");
    drop(submit);
    fixture.close();
    // Closing a closed session again stays a no-op, whatever holds the lock.
    let _later =
        crate::file_lock::ExclusiveFileLock::for_submission(&root, fixture.session).unwrap();
    fixture.close();
}

#[test]
fn an_abandoning_close_waits_for_running_gates() {
    let mut fixture = Fixture::new();
    let running = crate::gates::running_dir(&fixture.broker.main_root_path());
    std::fs::create_dir_all(&running).unwrap();
    // A pidfile that cannot be read counts as running.
    let pidfile = |gate: &str| running.join(format!("{}-{gate}.pid", fixture.session));
    let (tests, lint) = (pidfile("tests"), pidfile("lint"));
    let other = running.join(format!("{}-tests.pid", fixture.session + 1));
    for path in [&tests, &lint, &other] {
        std::fs::write(path, "unreadable").unwrap();
    }
    fixture.assert_refused("gates lint, tests are still running");
    std::fs::remove_file(&lint).unwrap();
    fixture.assert_refused("gate tests is still running");
    std::fs::remove_file(&tests).unwrap();
    fixture.close();
}
