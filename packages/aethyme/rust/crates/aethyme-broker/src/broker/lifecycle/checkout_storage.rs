//! Admitting a new checkout against free storage.

use super::*;

/// The storage refusal of `broker start`, naming what the pressure strip did
/// and how many closed checkouts still hold regenerable directories.
pub(super) fn storage_pressure_refusal(
    refusal: BrokerOpError,
    strip: &super::super::strip::CheckoutStripReport,
    freed: u64,
) -> BrokerOpError {
    let note = format!(
        "; {} closed checkout(s) held top-level regenerable directories before a strip pass moved {} director{} from {} of them into the trash and the deleter freed {freed} bytes (`aethyme storage status`)",
        strip.backlog.closed_with_regenerable,
        strip.directories_stripped,
        if strip.directories_stripped == 1 {
            "y"
        } else {
            "ies"
        },
        strip.checkouts_stripped,
    );
    match refusal {
        BrokerOpError::WorktreeRootUnavailable { path, reason } => {
            BrokerOpError::WorktreeRootUnavailable {
                path,
                reason: format!("{reason}{note}"),
            }
        }
        other => other,
    }
}

impl Broker {
    pub(super) fn preflight_session_checkout_storage(
        &self,
        placement: &WorktreePlacement,
    ) -> Result<(), BrokerOpError> {
        let configured_minimum = self.configured_worktree_minimum(placement.source)?;
        // Starts holding reservations passed this check before their
        // `worktree add`, which now runs outside the lifecycle claim; their
        // checkouts will still consume space, so count them against it.
        let in_flight = crate::start_reservation::live_reserved_paths(&self.main_root).len();
        let in_flight_bytes = if in_flight == 0 {
            0
        } else {
            (in_flight as u64).saturating_mul(self.estimated_checkout_bytes(&placement.root))
        };
        preflight_worktree_root(
            &self.main_root,
            &placement.root,
            placement.source,
            placement.source != WorktreeRootSource::RepositoryFallback,
            configured_minimum,
            crate::verification::removable_volume_unavailable_reason,
            |candidate| {
                crate::disk_headroom::available_headroom_at_or_above_for(&self.main_root, candidate)
                    .map(|headroom| headroom.bytes.saturating_sub(in_flight_bytes))
            },
        )
        .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
            path: placement.root.clone(),
            reason,
        })
    }

    /// Expected size of one new checkout under `root`: the median of the
    /// recorded sizes of checkouts directly under it, never below
    /// [`IN_FLIGHT_CHECKOUT_FLOOR_BYTES`].
    fn estimated_checkout_bytes(&self, root: &Path) -> u64 {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let records = crate::measurement::load_size_records(&self.main_root);
        let mut sizes = records
            .records
            .iter()
            .filter(|(path, _)| Path::new(path).parent() == Some(root.as_path()))
            .map(|(_, record)| record.bytes)
            .collect::<Vec<_>>();
        sizes.sort_unstable();
        let median = sizes.get(sizes.len() / 2).copied().unwrap_or(0);
        median.max(IN_FLIGHT_CHECKOUT_FLOOR_BYTES)
    }
}
