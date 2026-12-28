//! A closed checkout with artifact-use markers left by its producers.

use super::*;

pub(super) struct ArtifactUseReconcileFixture {
    pub(super) _owner: tempfile::TempDir,
    pub(super) _storage: crate::test_storage::TestStorage,
    pub(super) broker: crate::Broker,
    pub(super) session: crate::Session,
    pub(super) primary_root: PathBuf,
    pub(super) checkout_root: PathBuf,
}

impl ArtifactUseReconcileFixture {
    pub(super) fn new() -> Self {
        let (owner, storage, broker, session) = retirement_fixture();
        let primary_root = broker.main_root().to_path_buf();
        let checkout_root = PathBuf::from(&session.worktree_path);
        Self {
            _owner: owner,
            _storage: storage,
            broker,
            session,
            primary_root,
            checkout_root,
        }
    }

    pub(super) fn start_running_marker(&self, invocation_id: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;

        let admission = crate::file_lock::artifact_use::begin_artifact_use(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            invocation_id,
        )
        .unwrap();
        let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(mut producer) =
            admission
        else {
            panic!("artifact-use protocol should be available for this test");
        };

        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 2"]);
        command.process_group(0);
        let child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        producer
            .mark_process_started(&child, process_group)
            .unwrap();
        drop(producer);
        child
    }

    #[cfg(target_os = "macos")]
    pub(super) fn start_waiting_running_marker(&self, invocation_id: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;

        let admission = crate::file_lock::artifact_use::begin_artifact_use(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            invocation_id,
        )
        .unwrap();
        let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(mut producer) =
            admission
        else {
            panic!("artifact-use protocol should be available for this test");
        };

        let mut command = Command::new("sh");
        command.args(["-c", "read -r release_marker"]);
        command.stdin(std::process::Stdio::piped());
        command.process_group(0);
        let child = command.spawn().unwrap();
        let process_group = i32::try_from(child.id()).unwrap();
        producer
            .mark_process_started(&child, process_group)
            .unwrap();
        drop(producer);
        child
    }

    pub(super) fn start_predispatch_marker(&self, invocation_id: &str) {
        let admission = crate::file_lock::artifact_use::begin_artifact_use(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            invocation_id,
        )
        .unwrap();
        let crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) = admission
        else {
            panic!("artifact-use protocol should be available for this test");
        };
        drop(producer);
    }

    pub(super) fn close_and_bind(
        &mut self,
    ) -> (
        ClosedArtifactCheckoutCohort,
        crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    ) {
        self.broker
            .close_abandoning_unpushed(
                self.session.id,
                "explicit artifact-use reconciliation fixture",
            )
            .unwrap();

        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let deadline = Instant::now() + Duration::from_secs(15);
        for _ in 0..32 {
            let state = self
                .broker
                .store()
                .cleanup_cohort_scan_state(namespace)
                .unwrap();
            if state.as_ref().is_some_and(|state| {
                state.complete && state.unresolved_rows == 0 && state.pending_dirty_rows == 0
            }) {
                break;
            }
            self.broker
                .advance_cleanup_cohort_scan(Some(deadline))
                .unwrap();
        }
        let cohort = match self
            .broker
            .closed_artifact_checkout_cohort_for_session_readonly(
                self.session.id,
                &self.checkout_root,
                Some(deadline),
            )
            .unwrap()
        {
            ClosedArtifactCheckoutCohortResolution::Available(cohort) => cohort,
            ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
                panic!("fixture cohort refused: {}", reason.code())
            }
        };

        let repository = GitRepo::discover(&self.primary_root).unwrap();
        let git_common_dir = repository.git_common_dir().unwrap();
        let repository_key =
            crate::host_state::repository_key(&self.primary_root, Some(&git_common_dir));
        let host_database = self.broker.host_operation_database_path().unwrap();
        let registry = crate::worktree_registry::artifact_use_primary_root_witness_guard(
            &host_database,
            &self.primary_root,
            &repository_key,
        )
        .unwrap();
        (cohort, registry)
    }

    pub(super) fn marker_path(&self, invocation_id: &str) -> PathBuf {
        let runtime = self.primary_root.join(".aethyme/run/artifact-use");
        for entry in std::fs::read_dir(runtime).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_dir()
                || !entry.file_name().to_string_lossy().ends_with(".markers")
            {
                continue;
            }
            for marker_entry in std::fs::read_dir(entry.path()).unwrap() {
                let marker_entry = marker_entry.unwrap();
                let bytes = std::fs::read(marker_entry.path()).unwrap();
                let marker: crate::file_lock::artifact_use::ArtifactUseMarker =
                    serde_json::from_slice(&bytes).unwrap();
                if marker.session_id == self.session.id && marker.invocation_id == invocation_id {
                    return marker_entry.path();
                }
            }
        }
        panic!("fixture artifact-use marker was not found");
    }

    pub(super) fn plan(
        &self,
        cohort: &ClosedArtifactCheckoutCohort,
        registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    ) -> crate::file_lock::artifact_use::ArtifactUseReconcilePlan {
        crate::file_lock::artifact_use::plan_artifact_use_marker_reconciliation(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            cohort,
            registry,
        )
        .unwrap()
    }

    pub(super) fn apply(
        &self,
        cohort: &ClosedArtifactCheckoutCohort,
        registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
        digest: &str,
    ) -> std::io::Result<crate::file_lock::artifact_use::ArtifactUseReconcileReport> {
        crate::file_lock::artifact_use::apply_artifact_use_marker_reconciliation(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            cohort,
            registry,
            digest,
        )
    }

    pub(super) fn apply_with_after_unlink<F>(
        &self,
        cohort: &ClosedArtifactCheckoutCohort,
        registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
        digest: &str,
        after_unlink: F,
    ) -> std::io::Result<crate::file_lock::artifact_use::ArtifactUseReconcileReport>
    where
        F: FnMut(&Path, &str),
    {
        crate::file_lock::artifact_use::apply_artifact_use_marker_reconciliation_with_after_unlink(
            &self.primary_root,
            &self.checkout_root,
            self.session.id,
            cohort,
            registry,
            digest,
            after_unlink,
        )
    }
}

impl ArtifactUseReconcileFixture {
    /// Rewrite the session's witness as one saved without volume UUIDs
    /// before a mount renumbering, and its marker as a legacy marker.
    /// A remount renumbers every object on the volume, so both the
    /// repository's `.git` and the checkout root get new device numbers.
    /// A zero marker device means "the number the witness saw".
    pub(super) fn age_witness_and_marker(
        &mut self,
        marker_path: &Path,
        primary_marker_device: u64,
        checkout_marker_device: u64,
    ) -> u64 {
        let mut saved = self
            .broker
            .store()
            .spawned_worktree_instance_witness(self.session.id)
            .unwrap()
            .expect("spawn records a witness");
        saved.schema_version = 2;
        saved.volume_uuids = None;
        saved.git_admin_device += 1;
        saved.git_common_device += 1;
        saved.worktree_device += 1;
        saved.git_pointer_device += 1;
        let witnessed_device = saved.git_common_device;
        let witnessed_checkout_device = saved.worktree_device;
        let connection = rusqlite::Connection::open(self.broker.store().db_path()).unwrap();
        connection
            .execute(
                "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
                rusqlite::params![self.session.id, serde_json::to_string(&saved).unwrap()],
            )
            .unwrap();

        let bytes = std::fs::read(marker_path).unwrap();
        let mut marker: crate::file_lock::artifact_use::ArtifactUseMarker =
            serde_json::from_slice(&bytes).unwrap();
        marker.schema_version = 1;
        marker.primary_volume_uuid = None;
        marker.checkout_volume_uuid = None;
        marker.primary_device = if primary_marker_device == 0 {
            witnessed_device
        } else {
            primary_marker_device
        };
        marker.checkout_device = if checkout_marker_device == 0 {
            witnessed_checkout_device
        } else {
            checkout_marker_device
        };
        std::fs::write(marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();
        witnessed_device
    }
}

impl ArtifactUseReconcileFixture {
    /// Insert another session row the way `broker start` does; the real
    /// schema trigger queues its dirty row and bumps the cleanup revision.
    pub(super) fn start_other_session(&mut self, worktree: &Path) {
        let at = now_ms();
        rusqlite::Connection::open(self.broker.store().db_path())
            .unwrap()
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status,
                     cleanup_state, created_at, updated_at, last_activity_at)
                     VALUES (?1, 'agent/other', 'spawned', 'active', 'open', ?2, ?2, ?2)",
                rusqlite::params![worktree.to_string_lossy(), at],
            )
            .unwrap();
    }

    pub(super) fn index_snapshot(&mut self) -> (i64, i64, bool, i64) {
        let state = self
            .broker
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)
            .unwrap()
            .unwrap();
        (
            state.revision,
            state.after_session_id,
            state.complete,
            state.pending_dirty_rows,
        )
    }

    pub(super) fn review_cohort(&mut self) -> ClosedArtifactCheckoutCohortResolution {
        let session_id = self.session.id;
        let checkout_root = self.checkout_root.clone();
        self.broker
            .closed_artifact_checkout_cohort_for_session_readonly(session_id, &checkout_root, None)
            .unwrap()
    }
}

impl ArtifactUseReconcileFixture {
    /// Leave a quiescent marker from the current session, clean that
    /// session up, and start a fresh spawn at the same path, the way a
    /// reused task name does. Returns the predecessor's marker path.
    pub(super) fn retire_into_successor_at_same_path(&mut self, invocation_id: &str) -> PathBuf {
        let mut child = self.start_running_marker(invocation_id);
        child.wait().unwrap();
        let marker_path = self.marker_path(invocation_id);
        // Cleanup refuses an unsettled marker; set it aside so the
        // predecessor is cleaned, then restore it as the stale leftover.
        let leftover = std::fs::read(&marker_path).unwrap();
        std::fs::remove_file(&marker_path).unwrap();
        let report = self.broker.finish(self.session.id).unwrap();
        assert!(report.cleanup.completed && report.cleanup.worktree_removed);
        let handoff = self
            .broker
            .latest_handoff_for_session(self.session.id)
            .unwrap();

        // A successor at the predecessor's exact path, as adoption makes.
        let _reuse = crate::start_reservation::AllowRecordedPathReuse::enter();
        let successor = self
            .broker
            .start_worktree("retirement fixture", None)
            .unwrap();
        assert_eq!(successor.worktree_path, self.session.worktree_path);
        let created_at = successor.created_at.max(handoff.recorded_at + 1);
        rusqlite::Connection::open(self.broker.store().db_path())
            .unwrap()
            .execute(
                "UPDATE sessions SET created_at = ?1 WHERE id = ?2",
                rusqlite::params![created_at, successor.id],
            )
            .unwrap();
        self.session = self.broker.store().session(successor.id).unwrap();
        // Cleanup removed the checkout's now-empty artifact-use layout
        // with it, as it does for every checkout. A producer that left
        // this marker behind would have kept the layout, so bring the
        // layout back the way a producer's admission does before the
        // marker is restored into it.
        drop(
            crate::file_lock::artifact_use::begin_artifact_use(
                &self.primary_root,
                &self.checkout_root,
                self.session.id,
                "test:restore-layout",
            )
            .unwrap(),
        );
        for entry in std::fs::read_dir(marker_path.parent().unwrap()).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        std::fs::write(&marker_path, leftover).unwrap();
        marker_path
    }

    /// Age one session's saved witness to a pre-remount epoch (schema 2,
    /// every device renumbered) and give its worktree a declared inode,
    /// so the proof does not depend on the inode allocator.
    pub(super) fn age_saved_witness(&mut self, session_id: i64, worktree_inode: Option<u64>) {
        let mut saved = self
            .broker
            .store()
            .spawned_worktree_instance_witness(session_id)
            .unwrap()
            .expect("spawn records a witness");
        saved.schema_version = 2;
        saved.volume_uuids = None;
        saved.git_admin_device += 1;
        saved.git_common_device += 1;
        saved.worktree_device += 1;
        saved.git_pointer_device += 1;
        if let Some(inode) = worktree_inode {
            saved.worktree_inode = inode;
        }
        rusqlite::Connection::open(self.broker.store().db_path())
            .unwrap()
            .execute(
                "UPDATE spawned_worktree_instances SET witness_json = ?2 WHERE session_id = ?1",
                rusqlite::params![session_id, serde_json::to_string(&saved).unwrap()],
            )
            .unwrap();
    }

    /// Rewrite a marker as legacy schema 1 naming the given checkout
    /// object and the aged `.git` device number.
    pub(super) fn age_marker_naming(
        &mut self,
        marker_path: &Path,
        session_id: i64,
        inode: Option<u64>,
    ) {
        let witness = self
            .broker
            .store()
            .spawned_worktree_instance_witness(session_id)
            .unwrap()
            .unwrap();
        let mut marker: crate::file_lock::artifact_use::ArtifactUseMarker =
            serde_json::from_slice(&std::fs::read(marker_path).unwrap()).unwrap();
        marker.schema_version = 1;
        marker.primary_volume_uuid = None;
        marker.checkout_volume_uuid = None;
        marker.primary_device = witness.git_common_device;
        marker.checkout_device = witness.worktree_device;
        if let Some(inode) = inode {
            marker.checkout_inode = inode;
        }
        std::fs::write(marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();
    }
}

/// How the replacement link is evidenced in a handover fixture.
#[derive(Clone, Copy, Debug)]
pub(super) enum HandoverEvidence {
    /// The `session.replaced` event this binary writes.
    Recorded,
    /// No event, as an earlier binary left it: only the shared timestamp.
    LegacyTimestamp,
    /// No event and no shared timestamp: nothing links the two.
    None,
}

impl ArtifactUseReconcileFixture {
    /// The spawned owner closes; an adopted session then works in the
    /// same checkout, leaves a killed producer's marker, and is replaced
    /// by `start --adopt --replace-stale`. Returns the replaced session's
    /// id and its marker; `self.session` becomes the open successor.
    pub(super) fn hand_over_by_replace_stale(
        &mut self,
        evidence: HandoverEvidence,
    ) -> (i64, PathBuf) {
        let owner_id = self.session.id;
        self.broker
            .close_abandoning_unpushed(owner_id, "spawned owner closed before adoption")
            .unwrap();
        let checkout = self.checkout_root.clone();
        let stale = self
            .broker
            .adopt(&checkout, Some("stale adopted work"))
            .unwrap();
        self.session = stale.clone();
        let invocation_id = "handover-killed-producer";
        let mut child = self.start_running_marker(invocation_id);
        child.wait().unwrap();
        let marker = self.marker_path(invocation_id);

        let replaced = self
            .broker
            .adopt_with(
                &checkout,
                Some("successor"),
                crate::AdoptMode::ReplaceStale,
                None,
            )
            .unwrap();
        assert_eq!(replaced.outcome, crate::AdoptOutcome::Replaced);
        self.session = replaced.session;
        let db = rusqlite::Connection::open(self.broker.store().db_path()).unwrap();
        match evidence {
            HandoverEvidence::Recorded => {}
            HandoverEvidence::LegacyTimestamp | HandoverEvidence::None => {
                db.execute(
                    "DELETE FROM events WHERE kind = ?1",
                    [crate::events::SESSION_REPLACED],
                )
                .unwrap();
            }
        }
        if matches!(evidence, HandoverEvidence::None) {
            db.execute(
                "UPDATE sessions SET created_at = created_at + 1 WHERE id = ?1",
                [self.session.id],
            )
            .unwrap();
        }
        (stale.id, marker)
    }

    /// Close the current session, let the index catch up, and review.
    pub(super) fn close_and_review(&mut self) -> ClosedArtifactCheckoutCohortResolution {
        self.broker
            .close_abandoning_unpushed(self.session.id, "handover fixture")
            .unwrap();
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let deadline = Instant::now() + Duration::from_secs(15);
        for _ in 0..32 {
            let state = self
                .broker
                .store()
                .cleanup_cohort_scan_state(namespace)
                .unwrap();
            if state.as_ref().is_some_and(|state| {
                state.complete && state.unresolved_rows == 0 && state.pending_dirty_rows == 0
            }) {
                break;
            }
            self.broker
                .advance_cleanup_cohort_scan(Some(deadline))
                .unwrap();
        }
        self.review_cohort()
    }
}
