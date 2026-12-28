//! Archives over the size bound.

use super::*;

/// A checkout holding only a commit not yet on the default branch,
/// retired through an archive, whose commit then lands on the primary
/// checkout: the archive holds nothing that exists nowhere else.
/// Returns the archive.
pub(super) fn retired_then_landed(broker: &mut crate::Broker, label: &str) -> PathBuf {
    let (session, worktree) = closed(broker, label, |worktree| {
        let name = format!("{}.txt", label.replace(' ', "-"));
        std::fs::write(worktree.join(&name), "landed later\n").unwrap();
        git(worktree, &["add", &name]);
        git(
            worktree,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-qm",
                "work that lands",
            ],
        );
    });
    let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
    let report = archive_run(broker);
    assert_eq!(report.retired_archived, 1, "{report:#?}");
    let root = broker.main_root().to_path_buf();
    git(&root, &["merge", "-q", "--no-ff", "-m", "land", &head]);
    broker
        .newest_recovery_archive(session.id)
        .expect("the archive")
}

/// One bound pass with the test hooks set, returning its usage and the
/// pass telemetry.
pub(super) fn bound_pass(
    broker: &crate::Broker,
    skew_days: i64,
    extra_skew_ms: i64,
) -> (
    crate::storage_ledger::RecoveryArchiveUsage,
    serde_json::Value,
) {
    crate::broker::archive_bound::CLOCK_SKEW_MS_FOR_TEST
        .with(|skew| skew.set(skew_days * 86_400_000 + extra_skew_ms));
    crate::broker::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(Some(1)));
    let recorder = crate::phase_telemetry::Recorder::default();
    let usage = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(120))
    };
    crate::broker::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(0));
    crate::broker::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(None));
    let pass = recorder.attachments()["recovery_archive_bound_pass"].clone();
    (usage, pass)
}

pub(super) fn full_proofs() -> usize {
    crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get)
}

/// One bound pass, within the bound, whose rotation stops after
/// `stop` archives and which starts `walks` size walks at most.
pub(super) fn interrupted_pass(
    broker: &crate::Broker,
    stop: Option<usize>,
    walks: Option<usize>,
) -> (
    crate::storage_ledger::RecoveryArchiveUsage,
    serde_json::Value,
) {
    crate::cleanup_resolve::LISTING_STOPS_AFTER_FOR_TEST.with(|cell| cell.set(stop));
    crate::broker::archive_bound::WALKS_LEFT_FOR_TEST.with(|cell| cell.set(walks));
    let recorder = crate::phase_telemetry::Recorder::default();
    let usage = {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
    };
    crate::cleanup_resolve::LISTING_STOPS_AFTER_FOR_TEST.with(|cell| cell.set(None));
    crate::broker::archive_bound::WALKS_LEFT_FOR_TEST.with(|cell| cell.set(None));
    let pass = recorder.attachments()["recovery_archive_bound_pass"].clone();
    (usage, pass)
}

pub(super) fn archive_bytes(usage: &crate::storage_ledger::RecoveryArchiveUsage) -> (usize, u64) {
    (
        usage.pool.archives + usage.host_state.archives,
        usage.pool.bytes + usage.host_state.bytes,
    )
}

pub(super) fn forget_archive_bound_state(broker: &crate::Broker) -> (PathBuf, String) {
    let host_state = broker.storage_context().host_state_dir.clone().unwrap();
    let repository = broker.main_root().to_string_lossy().into_owned();
    crate::storage_ledger::record_archive_bound_state(
        &host_state,
        &repository,
        &crate::storage_ledger::ArchiveBoundState::default(),
    )
    .unwrap();
    (host_state, repository)
}

/// An archive the broker cannot vouch for, in host state (listed first).
pub(super) fn unowned_archive(broker: &crate::Broker) -> PathBuf {
    let archive = broker
        .recovery_archive_root()
        .unwrap()
        .join("990010-unowned");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(archive.join("content"), vec![0_u8; 1000]).unwrap();
    archive
}

/// The bound state, changed in place by `change`.
pub(super) fn change_archive_bound_state(
    broker: &crate::Broker,
    change: impl FnOnce(&mut crate::storage_ledger::ArchiveBoundState),
) -> crate::storage_ledger::ArchiveBoundState {
    let host_state = broker.storage_context().host_state_dir.clone().unwrap();
    let repository = broker.main_root().to_string_lossy().into_owned();
    let mut state = crate::storage_ledger::archive_bound_state(&host_state, &repository);
    change(&mut state);
    crate::storage_ledger::record_archive_bound_state(&host_state, &repository, &state).unwrap();
    state
}

pub(super) fn read_archive_bound_state(
    broker: &crate::Broker,
) -> crate::storage_ledger::ArchiveBoundState {
    change_archive_bound_state(broker, |_| {})
}
