use std::path::Path;
use std::time::Duration;

use super::super::{
    INSTALL_CAP_FILE, InstallCapSource, InstallSlot, InstallSlotError, InstallSlotReport,
    acquire_install_slot, active_pool_limit,
};
use super::InstallLane;
use crate::HostResourceCoordinator;
use crate::resources::{MEMORY_ADMISSION_OVERRIDE, MemoryAdmission};

fn host_with_one_ordinary_slot() -> tempfile::TempDir {
    let host = tempfile::tempdir().unwrap();
    std::fs::write(
        host.path().join(INSTALL_CAP_FILE),
        "[installs]\nmax_concurrent = 1\n",
    )
    .unwrap();
    host
}

fn acquire(
    host: &Path,
    session: i64,
    known_short: bool,
    parent: Option<&str>,
) -> Result<(InstallSlot, InstallSlotReport), InstallSlotError> {
    acquire_at(MemoryAdmission::Normal, host, session, known_short, parent)
}

/// Scripts the memory pressure, so the host's own cannot change a result.
fn acquire_at(
    memory: MemoryAdmission,
    host: &Path,
    session: i64,
    known_short: bool,
    parent: Option<&str>,
) -> Result<(InstallSlot, InstallSlotReport), InstallSlotError> {
    MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(Some(memory)));
    let acquired = acquire_install_slot(
        &host.join("host-resources.sqlite3"),
        Some(host),
        "repository",
        session,
        &host.join("checkout"),
        Duration::ZERO,
        parent,
        known_short,
        || Ok(()),
    );
    MEMORY_ADMISSION_OVERRIDE.with(|cell| cell.set(None));
    acquired
}

#[test]
fn critical_memory_pressure_closes_the_lane() {
    let host = host_with_one_ordinary_slot();
    let host = host.path();
    let (_long, _) = acquire(host, 1, false, None).unwrap();
    assert!(acquire_at(MemoryAdmission::Critical, host, 2, true, None).is_err());
    let (_short, report) = acquire_at(MemoryAdmission::Warning, host, 3, true, None).unwrap();
    assert_eq!(report.lane, InstallLane::Short);
}

#[test]
fn a_known_short_install_passes_a_full_ordinary_pool_one_at_a_time() {
    let host = host_with_one_ordinary_slot();
    let host = host.path();
    let (_long, report) = acquire(host, 1, false, None).unwrap();
    assert_eq!(report.lane, InstallLane::Ordinary);
    assert!(
        acquire(host, 2, false, None).is_err(),
        "unknown still waits"
    );

    let (short, report) = acquire(host, 3, true, None).unwrap();
    assert_eq!(
        (report.lane, report.limit, report.limit_source),
        (InstallLane::Short, 1, InstallCapSource::ShortLane)
    );
    assert_eq!(report.other_holders, 1);
    // The lane is taken: the next short one queues in the ordinary pool.
    let Err(InstallSlotError::Refused(refusal)) = acquire(host, 4, true, None) else {
        panic!("both lanes are full");
    };
    assert_eq!((refusal.holders, refusal.limit), (1, 1), "{refusal:?}");
    assert!(refusal.timed_out, "{refusal:?}");

    // A nested preparation runs under the short slot.
    let parent = short.lease_id().unwrap().to_owned();
    let (_nested, report) = acquire(host, 5, false, Some(&parent)).unwrap();
    assert_eq!(
        (report.lane, report.limit, report.limit_source),
        (InstallLane::Short, 1, InstallCapSource::ParentSlot)
    );
}

#[test]
fn a_taken_lane_falls_back_and_its_limit_is_not_the_ordinary_one() {
    let host = tempfile::tempdir().unwrap();
    let host = host.path();
    std::fs::write(
        host.join(INSTALL_CAP_FILE),
        "[installs]\nmax_concurrent = 3\n",
    )
    .unwrap();
    let (_short, _) = acquire(host, 1, true, None).unwrap();
    let coordinator = HostResourceCoordinator::open(&host.join("host-resources.sqlite3")).unwrap();
    assert_eq!(active_pool_limit(&coordinator), None);
    let (_second, report) = acquire(host, 2, true, None).unwrap();
    assert_eq!((report.lane, report.limit), (InstallLane::Ordinary, 3));
}

#[test]
fn a_lost_short_lease_is_replaced_in_the_short_lane() {
    let host = host_with_one_ordinary_slot();
    let host = host.path();
    let (_long, _) = acquire(host, 1, false, None).unwrap();
    let (mut short, _) = acquire(host, 2, true, None).unwrap();
    let grant = short.grant.clone().unwrap();
    HostResourceCoordinator::open(&host.join("host-resources.sqlite3"))
        .unwrap()
        .release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )
        .unwrap();
    // The ordinary pool is full, so only the short lane can replace it.
    assert!(short.renew_best_effort());
    assert_ne!(short.lease_id().unwrap(), grant.lease.lease_id);
}
