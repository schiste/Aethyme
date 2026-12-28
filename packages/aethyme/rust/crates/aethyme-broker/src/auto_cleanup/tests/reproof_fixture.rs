//! A closed checkout whose recorded device number no longer matches.

use super::*;

pub(super) fn rewrite_spawn_witness(
    broker: &mut crate::Broker,
    session_id: i64,
    witness: &crate::events::SpawnedWorktreeInstanceWitness,
) {
    let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
    connection
        .execute(
            "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
            rusqlite::params![session_id, serde_json::to_string(witness).unwrap()],
        )
        .unwrap();
    while !broker
        .refresh_cleanup_cohort_aliases(None)
        .unwrap()
        .unwrap()
        .complete
    {}
}

/// A closed spawned checkout whose saved witness is a schema-2 record of
/// the same objects under renumbered devices, with today's observation.
pub(super) struct RenumberFixture {
    pub(super) _owner: tempfile::TempDir,
    pub(super) _storage: crate::test_storage::TestStorage,
    pub(super) broker: crate::Broker,
    pub(super) session: crate::Session,
    pub(super) path: PathBuf,
    pub(super) saved: crate::events::SpawnedWorktreeInstanceWitness,
    pub(super) current: crate::events::SpawnedWorktreeInstanceWitness,
}

impl RenumberFixture {
    pub(super) fn new() -> Self {
        let (owner, storage, mut broker, session) = retirement_fixture();
        broker
            .close_abandoning_unpushed(session.id, "renumber evidence fixture")
            .unwrap();
        let path = PathBuf::from(&session.worktree_path);
        let current = GitRepo::discover(&path)
            .unwrap()
            .spawned_worktree_instance_witness()
            .expect("the live checkout has a witness");
        let mut saved = current.clone();
        saved.schema_version = 2;
        saved.volume_uuids = None;
        saved.worktree_device += 1000;
        saved.git_pointer_device += 1000;
        saved.git_admin_device += 1000;
        saved.git_common_device += 1000;
        let session = broker.store().session(session.id).unwrap();
        Self {
            _owner: owner,
            _storage: storage,
            broker,
            session,
            path,
            saved,
            current,
        }
    }

    pub(super) fn reproof(&self, session: &crate::Session) -> Result<(), ReproofFailure> {
        self.broker.renumbered_witness_reproof(
            session,
            &self.path,
            &self.saved,
            &self.current,
            None,
        )
    }

    /// The re-proof holds as built, and refuses naming `expected` after
    /// `change` (undone by `restore`) breaks one gathered condition.
    pub(super) fn assert_refused_by(
        &self,
        session: &crate::Session,
        change: impl FnOnce(),
        restore: impl FnOnce(),
        expected: &str,
    ) {
        assert_eq!(self.reproof(&self.session), Ok(()));
        change();
        let result = self.reproof(session);
        restore();
        match result {
            Err(ReproofFailure::Refused(reason)) => {
                assert!(reason.contains(expected), "{reason}");
                assert_eq!(kept_reason_code(&reason), "ownership_reproof_refused");
            }
            other => panic!("expected a refusal naming {expected:?}: {other:?}"),
        }
        assert_eq!(self.reproof(&self.session), Ok(()), "restored");
    }
}
