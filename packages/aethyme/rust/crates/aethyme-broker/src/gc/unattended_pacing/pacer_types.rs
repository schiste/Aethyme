//! The pacer and the values its gate returns.

use super::*;

/// Token bucket plus pressure back-off for one worker run.
pub(crate) struct UnattendedPacer {
    pub(super) rate: UnlinkRate,
    pub(super) disk_pressure: bool,
    pub(super) clock: Box<dyn PacingClock>,
    pub(super) pressure: Box<dyn PressureSignal>,
    pub(super) batch_entries: u32,
    pub(super) in_batch: u32,
    pub(super) batch_started: Option<Instant>,
    pub(super) installed_at: Instant,
    pub(super) limiter_slept: Duration,
    pub(super) memory_paused: Duration,
    pub(super) memory_warning_paused: Duration,
    pub(super) load_paused: Duration,
    pub(super) host_lock_waited: Duration,
    /// A whole-checkout charge is running: the disk-pressure lift does not
    /// apply to it, so checkout removal is always paced.
    pub(super) bulk_charge_active: bool,
    /// When the current batch of a read-only scan began.
    pub(super) scan_batch_started: Option<Instant>,
    pub(super) scan_limiter_slept: Duration,
    /// Where the host-wide single-deleter and judging locks live; `None`
    /// (foreground, tests that do not opt in, no host state directory)
    /// deletes unserialised, as a missing directory always did.
    pub(super) host_directory: Option<PathBuf>,
    /// The single-deleter slot while held, and since when.
    pub(super) host_slot: Option<(crate::file_lock::ExclusiveFileLock, Instant)>,
    /// Lanes pinning the slot for their whole length; while any does, the
    /// slot is not given back for pressure waits or hand-overs.
    pub(super) host_slot_pins: u32,
    pub(super) host_slot_held: Duration,
    /// Sleeps (rate limiter, pinned pressure waits) while the slot was held.
    pub(super) host_slot_slept: Duration,
    pub(super) judge_permit_waited: Duration,
    /// Why the last whole-checkout deletion gate refused, until taken.
    pub(super) deletion_refusal: Option<DeletionGate>,
    /// The host directory could not hold the slot at the last attempt:
    /// deletion runs unserialised, as a missing directory always did, until
    /// a later take succeeds.
    pub(super) host_slot_unavailable: bool,
    /// Another worker kept the slot through a tree-removal batch's wait in
    /// this pass: later batches refuse at once instead of waiting again,
    /// until the pass ends ([`clear_host_deleter_busy`]).
    pub(super) host_busy_this_pass: bool,
    pub(super) summary: UnattendedPacingSummary,
}

/// What the gate right before an unattended deletion decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeletionGate {
    /// Delete: the slot is held (or no host directory serialises deletion)
    /// and memory pressure is not elevated.
    Proceed,
    /// Memory pressure is elevated: do not delete now.
    MemoryBackoff,
    /// Another repository's worker kept the slot through the bounded wait.
    HostDeleterBusy,
}

/// How a request for the slot ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotTake {
    AlreadyHeld,
    AtOnce,
    AfterWait,
    /// No host directory: deletion runs unserialised.
    Unserialised,
    Busy,
}

/// What [`charge_bulk_unattended_removal`] did for one whole-checkout removal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BulkCharge {
    /// Entries paid for by sleeping after the removal.
    pub(crate) charged: u64,
    /// Entries Git's own removal already paid for at the configured rate:
    /// the bucket measures from when Git began deleting, so that time is not
    /// slept a second time. Never more than the entries charged for.
    pub(crate) credited: u64,
    /// Memory pressure outlasted the pacer's pause budget; the charge
    /// stopped and the caller must back off. Load never sets it.
    pub(crate) memory_backoff: bool,
    /// What the deadline left unpaid at the configured rate; the caller must
    /// not remove again before this much more time has passed.
    pub(crate) unpaid: Duration,
}

/// What a pressure check concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PressureVerdict {
    /// No pressure, or load cleared within the bounded wait.
    Clear,
    /// Load (or Linux I/O pressure) stayed elevated through the bounded
    /// wait: proceed, throttled.
    LoadThrottled,
    /// Memory pressure stayed at the warning level through the bounded
    /// wait: proceed, throttled harder than for load (the worker's checkout
    /// removal makes one removal and waits a long gap).
    MemoryWarningThrottled,
    /// Memory pressure outlasted the run's pause budget or the deadline: do
    /// not start (or stop resumably).
    MemoryBackoff,
}
