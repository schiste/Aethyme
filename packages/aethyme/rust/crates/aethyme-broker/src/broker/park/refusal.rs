//! Why a checkout is not parked.

/// Why a session's checkout is not parked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkRefusal {
    NotStale,
    HolderUnknown,
    CheckoutMissing,
    NotOwned,
    OperationRunning,
    OperationUnknown,
    GateRunning,
    GatesUnknown,
    StartReserved,
    OpenSession,
    ProcessUsingCheckout,
    ProcessUseUnknown,
    /// An unexpired explicit lease holds the session before its idle window.
    ExplicitLease,
    /// The checkout holds unsaved work and the session is not yet idle long
    /// enough, or its files moved within that time.
    DirtyNotIdle,
    /// Report-only: the checkout holds unsaved work and
    /// [`PARK_DIRTY_ENABLED_KEY`] is off.
    WouldParkDirty,
    SnapshotNestedRepository,
    SnapshotIndexFlags,
    SnapshotSubmoduleUnsaved,
    SnapshotTooLarge,
    SnapshotEnvironmentDenied,
    /// Any other snapshot failure (time, Git, I/O, an unborn HEAD): nothing
    /// is removed that the snapshot does not hold.
    SnapshotFailed,
    /// The snapshot ran out of its whole fresh budget ([`PARK_SNAPSHOT_BUDGET`]):
    /// the checkout is too slow to snapshot, and examining it first on every
    /// run would stall the lane behind it, so it is backed off like a lasting
    /// refusal (the refused map, [`PARK_REFUSAL_BACKOFF_MS`]) and the pass
    /// goes on to the next candidate.
    SnapshotDeadline,
    /// The parked-record map is full of records of dirty parks, which are
    /// never evicted: no new park is recorded.
    RecordsFull,
    NotExamined,
    LifecycleBusy,
    Changed,
    /// A lock on the checkout is held right now (a live producer, or
    /// the protocol or the lock could not be read): transient.
    CheckoutBusy,
    /// The checkout's artifact-use lock is free but producer markers remain
    /// that are not proved gone: lasting, backed off like the other lasting
    /// refusals (the refused map), which clears when the session's activity
    /// moves.
    CheckoutUnknownProducer,
    /// The move into the trash failed and the checkout is still there. The
    /// cause (an environment that cannot be destroyed, a folder that cannot
    /// be renamed) usually outlasts a pass, and each attempt first pays for a
    /// whole snapshot and holds the lifecycle claim, so it is backed off.
    TrashRefused,
    WorktreeState,
}

impl ParkRefusal {
    /// The reason code, as shown in reports.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotStale => "not_stale",
            Self::HolderUnknown => "holder_unknown",
            Self::CheckoutMissing => "checkout_missing",
            Self::NotOwned => "not_owned",
            Self::OperationRunning => "operation_running",
            Self::OperationUnknown => "operation_unknown",
            Self::GateRunning => "gate_running",
            Self::GatesUnknown => "gates_unknown",
            Self::StartReserved => "start_reserved",
            Self::OpenSession => "open_session",
            Self::ProcessUsingCheckout => "process_using_checkout",
            Self::ProcessUseUnknown => "process_use_unknown",
            Self::ExplicitLease => "explicit_lease",
            Self::DirtyNotIdle => "dirty_not_idle",
            Self::WouldParkDirty => "would_park_dirty",
            Self::SnapshotNestedRepository => "nested_repository",
            Self::SnapshotIndexFlags => "index_flags",
            Self::SnapshotSubmoduleUnsaved => "submodule_unsaved",
            Self::SnapshotTooLarge => "too_large",
            Self::SnapshotEnvironmentDenied => "environment_denied",
            Self::SnapshotFailed => "snapshot_failed",
            Self::SnapshotDeadline => "snapshot_deadline",
            Self::RecordsFull => "records_full",
            Self::NotExamined => "not_examined",
            Self::LifecycleBusy => "lifecycle_busy",
            Self::Changed => "changed",
            Self::CheckoutBusy => "checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_unknown_producer",
            Self::TrashRefused => "trash_refused",
            Self::WorktreeState => "worktree_state",
        }
    }

    /// The counter one refusal for this reason adds.
    pub(crate) const fn counter(self) -> &'static str {
        match self {
            Self::NotStale => "checkout_park_refused_not_stale",
            Self::HolderUnknown => "checkout_park_refused_holder_unknown",
            Self::CheckoutMissing => "checkout_park_refused_checkout_missing",
            Self::NotOwned => "checkout_park_refused_not_owned",
            Self::OperationRunning => "checkout_park_refused_operation_running",
            Self::OperationUnknown => "checkout_park_refused_operation_unknown",
            Self::GateRunning => "checkout_park_refused_gate_running",
            Self::GatesUnknown => "checkout_park_refused_gates_unknown",
            Self::StartReserved => "checkout_park_refused_start_reserved",
            Self::OpenSession => "checkout_park_refused_open_session",
            Self::ProcessUsingCheckout => "checkout_park_refused_process_using_checkout",
            Self::ProcessUseUnknown => "checkout_park_refused_process_use_unknown",
            Self::ExplicitLease => "checkout_park_refused_explicit_lease",
            Self::DirtyNotIdle => "checkout_park_refused_dirty_not_idle",
            Self::WouldParkDirty => "checkout_park_refused_would_park_dirty",
            Self::SnapshotNestedRepository => "checkout_park_refused_nested_repository",
            Self::SnapshotIndexFlags => "checkout_park_refused_index_flags",
            Self::SnapshotSubmoduleUnsaved => "checkout_park_refused_submodule_unsaved",
            Self::SnapshotTooLarge => "checkout_park_refused_too_large",
            Self::SnapshotEnvironmentDenied => "checkout_park_refused_environment_denied",
            Self::SnapshotFailed => "checkout_park_refused_snapshot_failed",
            Self::SnapshotDeadline => "checkout_park_refused_snapshot_deadline",
            Self::RecordsFull => "checkout_park_refused_records_full",
            Self::NotExamined => "checkout_park_refused_not_examined",
            Self::LifecycleBusy => "checkout_park_refused_lifecycle_busy",
            Self::Changed => "checkout_park_refused_changed",
            Self::CheckoutBusy => "checkout_park_refused_checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_park_refused_checkout_unknown_producer",
            Self::TrashRefused => "checkout_park_refused_trash_refused",
            Self::WorktreeState => "checkout_park_refused_worktree_state",
        }
    }

    /// The counter a hard stop adds besides its refusal counter: something
    /// in or around the checkout that no deadline, switch or age overrides.
    pub(crate) const fn hard_stop_counter(self) -> Option<&'static str> {
        Some(match self {
            Self::ProcessUsingCheckout => "checkout_park_hard_stop_process_using_checkout",
            Self::ProcessUseUnknown => "checkout_park_hard_stop_process_use_unknown",
            Self::CheckoutBusy => "checkout_park_hard_stop_checkout_busy",
            Self::CheckoutUnknownProducer => "checkout_park_hard_stop_checkout_unknown_producer",
            Self::SnapshotNestedRepository => "checkout_park_hard_stop_nested_repository",
            Self::SnapshotIndexFlags => "checkout_park_hard_stop_index_flags",
            Self::SnapshotSubmoduleUnsaved => "checkout_park_hard_stop_submodule_unsaved",
            Self::SnapshotTooLarge => "checkout_park_hard_stop_too_large",
            Self::SnapshotEnvironmentDenied => "checkout_park_hard_stop_environment_denied",
            Self::SnapshotFailed => "checkout_park_hard_stop_snapshot_failed",
            Self::SnapshotDeadline => "checkout_park_hard_stop_snapshot_deadline",
            _ => return None,
        })
    }

    /// A refusal that outlasts a pass and is not asked again for
    /// [`PARK_REFUSAL_BACKOFF_MS`] unless the session's activity moves;
    /// every other refusal is judged again at the next pass.
    pub(super) const fn lasting(self) -> bool {
        matches!(
            self,
            Self::NotOwned
                | Self::CheckoutMissing
                | Self::WorktreeState
                | Self::DirtyNotIdle
                | Self::WouldParkDirty
                | Self::SnapshotNestedRepository
                | Self::SnapshotIndexFlags
                | Self::SnapshotSubmoduleUnsaved
                | Self::SnapshotTooLarge
                | Self::SnapshotDeadline
                | Self::CheckoutUnknownProducer
                | Self::TrashRefused
        )
    }
}
