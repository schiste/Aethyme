//! One install slot and its release on drop.

use super::*;

/// One held install slot. Dropping it releases the lease.
pub(crate) struct InstallSlot {
    /// Absent for a slot borrowed from a parent preparation.
    pub(super) coordinator: Option<HostResourceCoordinator>,
    pub(super) grant: Option<HostResourceGrant>,
    /// What a lost lease is asked for again with.
    pub(super) request: Option<InstallSlotRequest>,
    pub(super) warned: bool,
}

/// The facts a replacement slot request is built from.
#[derive(Clone)]
pub(super) struct InstallSlotRequest {
    pub(super) repository: String,
    pub(super) session_id: i64,
    pub(super) worktree: std::path::PathBuf,
    pub(super) limit: u32,
    pub(super) lane: InstallLane,
}

impl InstallSlot {
    /// Renew the lease; the preparation heartbeat calls this while steps run.
    /// A lease the pool already gave up on (expired and quarantined, which
    /// cannot be renewed again) is released and asked for afresh without
    /// waiting, so the install holds a counted slot again. A failure is
    /// reported, counted and otherwise ignored: an install that already
    /// started is never stopped for its slot (admitting one install too many
    /// later is the accepted cost). Returns whether the slot is held.
    pub(crate) fn renew_best_effort(&mut self) -> bool {
        let (Some(coordinator), Some(grant)) = (self.coordinator.as_mut(), self.grant.as_mut())
        else {
            return true;
        };
        let error = match coordinator.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            INSTALL_SLOT_TTL_SECONDS,
        ) {
            Ok(lease) => {
                grant.lease = lease;
                return true;
            }
            Err(error) => error,
        };
        crate::phase_telemetry::add("install_slot_renewal_failed", Duration::ZERO);
        if self.reacquire() {
            return true;
        }
        if !self.warned {
            self.warned = true;
            eprintln!(
                "warning: aethyme could not renew the preparation install slot; the install continues: {error}"
            );
        }
        false
    }

    /// Replace a lost lease with a new one, if the pool admits it now.
    fn reacquire(&mut self) -> bool {
        let _span = crate::phase_telemetry::span("install_slot_reacquire");
        let (Some(coordinator), Some(grant), Some(request)) = (
            self.coordinator.as_mut(),
            self.grant.as_ref(),
            self.request.clone(),
        ) else {
            return false;
        };
        // The lost lease still counts against the pool while this process
        // lives, so give its unit back first.
        crate::warn_unrecorded(
            "give back the lost install slot's unit",
            coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ),
        );
        let replacement = request.lane.retarget(install_slot_request(
            &request.repository,
            request.session_id,
            &request.worktree,
            request.limit,
        ));
        match coordinator.acquire_with_wait(&replacement, Duration::ZERO, |_| {}) {
            Ok(replacement) => {
                crate::phase_telemetry::add("install_slot_reacquired", Duration::ZERO);
                self.grant = Some(replacement);
                self.warned = false;
                true
            }
            Err(_) => {
                crate::phase_telemetry::add("install_slot_reacquire_refused", Duration::ZERO);
                false
            }
        }
    }

    /// The lease id nested preparations reuse, when this slot holds one.
    pub(crate) fn lease_id(&self) -> Option<&str> {
        self.grant
            .as_ref()
            .map(|grant| grant.lease.lease_id.as_str())
    }
}

impl Drop for InstallSlot {
    fn drop(&mut self) {
        self.release_inner();
    }
}
