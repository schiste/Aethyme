//! The service's health check.

use super::*;

/// How one `broker status` look at this repository's GC service ended. Every
/// look ends in exactly one of these and counts it ([`ServiceCheck::counter`]),
/// so a metrics line always says which branch ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum ServiceCheck {
    /// No home directory, git common directory or repository identity
    /// marker: there is no service namespace to read.
    IdentityUnavailable,
    /// The service directory or its plan could not be read.
    RecordUnreadable,
    /// Neither a plan nor a unit file is recorded: no service is installed.
    NotInstalled,
    /// A plan without a unit file, a unit file without a plan, or a plan
    /// naming no router or installation root: nothing to rebind.
    RecordIncomplete,
    /// The recorded router is the one `current` selects.
    BindingCurrent,
    /// The installation's `current` selector cannot be read: proves nothing.
    BindingUnknown,
    /// An earlier lock or receipt failure in this process stops it starting
    /// anything again.
    Latched,
    /// An App Sandbox process could not reach launchd.
    Sandboxed,
    /// This process could not name its own executable.
    RunningUnknown,
    /// The status may not write (a compatibility read-only open): the
    /// binding is classified, counted and advised, and nothing is scheduled.
    ReadOnly,
    /// The binding is stale or gone, but this process does not run the
    /// router the installation's `current` selector names (canonical paths
    /// compared), so it may not rebind the service.
    NotCurrentRouter,
    /// The binding is stale or gone and this process runs the current
    /// router: what it did about it.
    Refresh(ScheduledRefresh),
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl ServiceCheck {
    /// The phase counter this outcome adds: a fixed name, never a path or id.
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Self::IdentityUnavailable => "gc_service_status_identity_unavailable",
            Self::RecordUnreadable => "gc_service_status_record_unreadable",
            Self::NotInstalled => "gc_service_status_not_installed",
            Self::RecordIncomplete => "gc_service_status_record_incomplete",
            Self::BindingCurrent => "gc_service_status_binding_current",
            Self::BindingUnknown => "gc_service_status_binding_unknown",
            Self::Latched => "gc_service_refresh_latched",
            Self::Sandboxed => "gc_service_refresh_sandboxed",
            Self::RunningUnknown => "gc_service_refresh_running_unknown",
            Self::ReadOnly => "gc_service_refresh_read_only",
            Self::NotCurrentRouter => "gc_service_refresh_not_current_router",
            Self::Refresh(ScheduledRefresh::Started) => "gc_service_refresh_scheduled",
            Self::Refresh(ScheduledRefresh::BackingOff) => "gc_service_refresh_backing_off",
            Self::Refresh(ScheduledRefresh::Contended) => "gc_service_refresh_contended",
            Self::Refresh(ScheduledRefresh::LockUnavailable) => {
                "gc_service_refresh_lock_unavailable"
            }
            Self::Refresh(ScheduledRefresh::ReceiptUnwritable) => {
                "gc_service_refresh_receipt_unwritable"
            }
            Self::Refresh(ScheduledRefresh::StartFailed) => "gc_service_refresh_start_failed",
        }
    }

    /// Add this outcome's counter to the running command's phase telemetry.
    pub(crate) fn count(self) {
        crate::phase_telemetry::add(self.counter(), Duration::ZERO);
    }

    /// The evidence line the advice carries, when this look acted or held
    /// back. A lock file this process cannot open is its own sandbox, not
    /// news for every status call: counted, said nowhere.
    pub(super) fn evidence(self) -> Option<&'static str> {
        match self {
            Self::Refresh(ScheduledRefresh::LockUnavailable) => None,
            Self::Refresh(scheduled) => Some(scheduled.describe()),
            _ => None,
        }
    }
}
