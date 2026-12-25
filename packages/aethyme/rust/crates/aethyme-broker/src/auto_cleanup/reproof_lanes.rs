//! Which lane re-proves checkout ownership.

use super::*;

/// What a closed checkout cohort will authorize. Marker review removes only
/// artifact-use markers, so it tolerates a renumbered mount on a witness saved
/// without volume UUIDs and never advances the index.
///
/// `Reclaim` (GC: ignored-directory reclamation and the checkout compaction
/// decision), `Retirement` (the retirement plan and archive cleanup a
/// compaction runs, which recheck that cohort) and `CheckoutRemoval`
/// (automatic whole-checkout removal) can delete checkout contents. All
/// three compare the witness exactly and, when that fails, accept only the
/// shared ownership re-proof ([`Broker::checkout_ownership_reproof`]); they
/// build the same cohort and differ only in the lane their telemetry names.
/// Artifact reclamation's final unlink guard re-makes
/// the filesystem half of the same re-proof
/// ([`ClosedArtifactCheckoutCohort::matches_checkout_instance`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClosedCohortPurpose {
    Reclaim,
    Retirement,
    CheckoutRemoval,
    MarkerReview,
}

impl ClosedCohortPurpose {
    pub(super) fn reclaims(self) -> bool {
        matches!(
            self,
            Self::Reclaim | Self::Retirement | Self::CheckoutRemoval
        )
    }

    pub(super) fn reproof_lane(self) -> OwnershipReproofLane {
        match self {
            Self::CheckoutRemoval | Self::MarkerReview => OwnershipReproofLane::Automatic,
            Self::Reclaim => OwnershipReproofLane::Gc,
            Self::Retirement => OwnershipReproofLane::Retirement,
        }
    }
}

/// The re-proof that authorized a reclaim whose saved spawn witness no longer
/// matched exactly: macOS renumbered the mounts of a schema-2 witness.
pub(crate) const OWNERSHIP_REPROOF_DEVICE_RENUMBER: &str = "device_renumber";

/// The re-proof that authorized a reclaim whose saved identity recorded
/// volume UUIDs that still match today while the device numbers changed (a
/// finish-cleanup recovery proof saved before a remount).
pub(crate) const OWNERSHIP_REPROOF_VOLUME_UUID: &str = "volume_uuid";

/// Which deletion lane asked for an ownership re-proof; it names the
/// telemetry counters. Every lane uses the same proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnershipReproofLane {
    /// Automatic whole-checkout removal (`auto_cleanup_ownership_reproof_*`).
    Automatic,
    /// GC reclamation and checkout compaction (`gc_ownership_reproof_*`).
    Gc,
    /// The retirement plan and archive cleanup a checkout compaction runs,
    /// which recheck the cohort GC chose (`retirement_ownership_reproof_*`).
    Retirement,
    /// `finish` / `finish cleanup` and its interrupted-cleanup recovery
    /// proof (`finish_ownership_reproof_*`).
    Finish,
    /// The same proof made again for a read-only plan, a report or a recheck
    /// of a decision another call already counted: it records nothing, so
    /// each decision and removal is counted once.
    Quiet,
}

impl OwnershipReproofLane {
    /// `(reproved, refused, unavailable, registration phase)` counter names.
    pub(super) fn counters(
        self,
    ) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
        match self {
            Self::Automatic => Some((
                "auto_cleanup_ownership_reproved",
                "auto_cleanup_ownership_reproof_refused",
                "auto_cleanup_ownership_reproof_unavailable",
                "auto_cleanup_ownership_reproof_registration",
            )),
            Self::Gc => Some((
                "gc_ownership_reproved",
                "gc_ownership_reproof_refused",
                "gc_ownership_reproof_unavailable",
                "gc_ownership_reproof_registration",
            )),
            Self::Retirement => Some((
                "retirement_ownership_reproved",
                "retirement_ownership_reproof_refused",
                "retirement_ownership_reproof_unavailable",
                "retirement_ownership_reproof_registration",
            )),
            Self::Finish => Some((
                "finish_ownership_reproved",
                "finish_ownership_reproof_refused",
                "finish_ownership_reproof_unavailable",
                "finish_ownership_reproof_registration",
            )),
            Self::Quiet => None,
        }
    }
}
