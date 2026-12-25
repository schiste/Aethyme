//! Which lane ran, and the checkout trash backlog.

use super::*;

/// What the artifact cache lane of one sweep pass did: it ran, or why it
/// returned without inspecting the namespace. A pass that reclaimed nothing
/// says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactSweepLane {
    /// The lane inspected the namespace (it may still have stopped at its
    /// budget: see `complete`).
    Ran,
    /// Another GC owned the repository's GC lock, normally the detached
    /// worker running this same lane with its own, larger budget.
    GcLockHeld,
    /// `artifact_sweep_budget_ms = 0` disables the lane.
    Disabled,
    /// Strict cleanup pauses the lane (whole-checkout cleanup may still run).
    PausedByStrictCleanup,
    /// An inline pass inside its cadence window.
    Spaced,
}

impl ArtifactSweepLane {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Ran => "ran",
            Self::GcLockHeld => "gc_lock_held",
            Self::Disabled => "disabled",
            Self::PausedByStrictCleanup => "paused_by_strict_cleanup",
            Self::Spaced => "spaced",
        }
    }
}

/// The checkout trash this repository recorded, as one sweep pass found it:
/// how much the paced host deleter can work on, how much still waits for a
/// confirmation, and how many entries the pass confirmed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CheckoutTrashBacklog {
    /// Entries recorded in the trash.
    pub recorded: usize,
    /// Confirmed entries the paced deleter can delete now.
    pub deletable: usize,
    /// Entries still unconfirmed: their mover is not proven gone (a pending
    /// entry held with a changed identity counts in `identity_changed`).
    pub pending: usize,
    /// Of `pending`, entries over a day old whose mover's start time was
    /// unreadable, so no process table can ever prove it gone.
    pub stale_pending: usize,
    /// Stale entries this pass confirmed under the explicit-apply proofs.
    pub confirmed_this_pass: usize,
    /// When the oldest deletable entry was moved in; it moves forward as the
    /// paced deleter (which takes the oldest first) drains the trash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_deletable_created_ms: Option<i64>,
    /// Stale rows dropped by this pass: no entry by that name exists in a
    /// trash that is present, so nothing was left to delete.
    pub dropped_missing_this_pass: usize,
    /// Unconfirmable rows kept by this pass, by why: not a day old yet ...
    pub kept_too_young: usize,
    /// ... something else has the entry's name ...
    pub kept_identity_changed: usize,
    /// ... an open session uses the path ...
    pub kept_session_in_use: usize,
    /// ... or the trash could not be read as recorded (unmounted volume).
    pub kept_trash_unavailable: usize,
    /// Confirmed rows dropped by this pass: no entry by that name in a
    /// trash that is present, private, marked and on the recorded device.
    pub confirmed_dropped_missing_this_pass: usize,
    /// Rows this pass rebound to the device their trash is on now after a
    /// remount (confirmed and pending; a pending row stays pending) ...
    pub rebound_this_pass: usize,
    /// ... rows recording another device that failed their own proof ...
    pub rebind_refused_this_pass: usize,
    /// ... and trash directories whose proven rows recorded more than one
    /// old device (several remounts; an observation, each row was still
    /// rebound on its own proof).
    pub rebind_proven_old_devices_mixed_this_pass: usize,
    /// Entries present with another identity than recorded (confirmed ones,
    /// and pending ones held on another device): never deleted and not
    /// `deletable`, so they neither keep the trash behind nor count as a
    /// deleter that is not draining.
    pub identity_changed: usize,
    /// Of those, by cause: the recorded inode on another device (the volume
    /// was mounted again) ...
    pub identity_changed_device: usize,
    /// ... another inode ...
    pub identity_changed_inode: usize,
    /// ... or not a real directory.
    pub identity_changed_not_a_directory: usize,
    /// Confirmed entries out of `deletable` because they failed to delete
    /// [`crate::checkout_trash::TRASH_FAILURE_REPORT_AFTER`] times.
    pub failing: usize,
    /// Confirmed entries out of `deletable` because the last deleter run
    /// found a process using them.
    pub in_use: usize,
}

impl CheckoutTrashBacklog {
    /// Confirmed entries that are not `deletable` for a reason other than
    /// their deletion: identity changed, failing or in use. Read by the
    /// GC service's receipts, which only the macOS service writes.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn held_back(&self) -> usize {
        self.identity_changed
            .saturating_add(self.failing)
            .saturating_add(self.in_use)
    }
}
