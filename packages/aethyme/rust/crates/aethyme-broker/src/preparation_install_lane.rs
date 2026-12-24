//! The short lane: one extra host slot for installs known to be short.
//!
//! The ordinary install pool is first come, first served across every
//! repository, so an install that takes seconds can queue behind several that
//! take minutes. A preparation whose last finished run with the same inputs
//! was short (see `preparation_install_history`) may instead take the one unit
//! of [`SHORT_INSTALL_POOL`], so the host runs at most one install more than
//! the ordinary limit.
//!
//! The lane is only tried, never waited for: when it is not free at once the
//! preparation queues in the ordinary pool exactly as it would without the
//! lane, so the lane cannot make a preparation slower. It keeps that place
//! even if the lane frees first. An install that runs long in the lane is
//! left to finish; its recorded time sends the next one to the ordinary pool.
//!
//! Pressure never takes a pool below one unit, so a second pool would allow
//! two installs at critical memory pressure, where the host should run one.
//! The lane is therefore closed at critical pressure.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{
    INSTALL_POOL, InstallCapSource, InstallSlot, InstallSlotReport, InstallSlotRequest,
    install_holders, install_slot_request,
};
use crate::resources::{MemoryAdmission, memory_admission_for};
use crate::{HostResourceCoordinator, HostResourceKind, HostResourceRequest};

/// The host capacity pool of the short lane.
pub(crate) const SHORT_INSTALL_POOL: &str = "aethyme-prepare-installs-short";
/// The lane's limit. It is not configurable.
pub(crate) const SHORT_INSTALL_LIMIT: u32 = 1;

/// Which of the two install pools a slot is drawn from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallLane {
    Ordinary,
    Short,
}

impl InstallLane {
    /// The lane's host capacity pool.
    pub(crate) fn pool(self) -> &'static str {
        match self {
            Self::Ordinary => INSTALL_POOL,
            Self::Short => SHORT_INSTALL_POOL,
        }
    }

    /// The lane whose pool is `pool`, if it is an install pool.
    pub(crate) fn of_pool(pool: &str) -> Option<Self> {
        [Self::Ordinary, Self::Short]
            .into_iter()
            .find(|lane| lane.pool() == pool)
    }

    /// `request`, drawing from this lane's pool.
    pub(crate) fn retarget(self, mut request: HostResourceRequest) -> HostResourceRequest {
        for requirement in &mut request.resources {
            if let HostResourceKind::Capacity { pool, .. } = &mut requirement.resource {
                *pool = self.pool().into();
            }
        }
        request
    }
}

/// The short lane's slot, if it is free now. `None` sends the caller to the
/// ordinary pool, whatever the reason.
pub(super) fn try_short_lane(
    resource_db_path: &Path,
    repository: &str,
    session_id: i64,
    worktree: &Path,
) -> Option<(InstallSlot, InstallSlotReport)> {
    let started = Instant::now();
    let lane = InstallLane::Short;
    let request = lane.retarget(install_slot_request(
        repository,
        session_id,
        worktree,
        SHORT_INSTALL_LIMIT,
    ));
    if memory_admission_for(&request) == MemoryAdmission::Critical {
        crate::phase_telemetry::add("install_slot_short_lane_closed_by_memory", Duration::ZERO);
        return None;
    }
    let admitted = HostResourceCoordinator::open(resource_db_path).and_then(|mut coordinator| {
        let grant = coordinator.acquire_with_wait(&request, Duration::ZERO, |_| {})?;
        Ok((coordinator, grant))
    });
    let Ok((coordinator, grant)) = admitted else {
        crate::phase_telemetry::add("install_slot_short_lane_fallback", Duration::ZERO);
        return None;
    };
    crate::phase_telemetry::add("install_slot_wait", started.elapsed());
    crate::phase_telemetry::add("install_slot_admitted", Duration::ZERO);
    crate::phase_telemetry::add("install_slot_short_lane_admitted", Duration::ZERO);
    let other_holders = install_holders(
        &coordinator,
        Some(&grant.lease.lease_id),
        &[InstallLane::Ordinary, InstallLane::Short],
    );
    let report = InstallSlotReport {
        limit: SHORT_INSTALL_LIMIT,
        limit_source: InstallCapSource::ShortLane,
        lane,
        wait_ms: super::elapsed_ms(started),
        other_holders,
        configuration_warning: None,
        renewal_failures: 0,
    };
    let slot = InstallSlot {
        coordinator: Some(coordinator),
        grant: Some(grant),
        request: Some(InstallSlotRequest {
            repository: repository.to_owned(),
            session_id,
            worktree: worktree.to_path_buf(),
            limit: SHORT_INSTALL_LIMIT,
            lane,
        }),
        warned: false,
    };
    Some((slot, report))
}

#[cfg(test)]
#[path = "preparation_install_lane/tests.rs"]
mod tests;
