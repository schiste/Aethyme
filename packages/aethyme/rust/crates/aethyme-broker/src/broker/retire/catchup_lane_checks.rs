//! Whose catch-up lane runs, and whether one is needed.

use super::*;

impl Broker {
    /// Whether a catch-up lane process of this repository is alive (holding
    /// the host lane or waiting for it): its lane-process lock is held. The
    /// probe takes the lock for an instant without writing anything; a line
    /// left by a lane that died is ignored while the lock is free.
    pub(crate) fn checkout_trash_lane_process_present(&self, host_dir: &Path) -> bool {
        matches!(
            crate::checkout_trash::probe_catchup_lane_lock(
                &self.checkout_trash_repository_lane_lock_path(host_dir)
            ),
            crate::checkout_trash::CatchupLaneProbe::Held(_)
        )
    }

    /// Whether the worker should start a catch-up lane process for this
    /// repository (the environment gates aside): an entry the deleter can
    /// delete (not only unconfirmed, failing or in-use ones), and no lane
    /// process of this repository alive, holding or waiting.
    pub(crate) fn checkout_trash_catchup_needed(&self, host_dir: Option<&Path>) -> bool {
        let rows = self.checkout_trash_rows();
        if rows.is_empty() || self.checkout_trash_deletable_backlog(&rows).entries == 0 {
            return false;
        }
        !host_dir.is_some_and(|dir| {
            self.checkout_trash_lane_process_present(dir)
                || self.checkout_trash_catchup_lane_state(dir) == CatchupLaneState::ThisRepository
        })
    }

    /// Whose catch-up lane, if any, is live on this host, read from the
    /// lane lock's holder line without taking the lock (a lane empties the
    /// line when it lets go): a line naming a live process is a live lane,
    /// this repository's when it names this repository. A line naming no
    /// repository counts as another's.
    pub(crate) fn checkout_trash_catchup_lane_state(&self, host_dir: &Path) -> CatchupLaneState {
        match crate::checkout_trash::probe_catchup_lane_lock(
            &host_dir.join(TRASH_CATCHUP_LOCK_FILE),
        ) {
            crate::checkout_trash::CatchupLaneProbe::Free => CatchupLaneState::Free,
            crate::checkout_trash::CatchupLaneProbe::Held(holder) => {
                if holder
                    .and_then(|holder| holder.repository)
                    .is_some_and(|repository| self.is_this_repository(&repository))
                {
                    CatchupLaneState::ThisRepository
                } else {
                    CatchupLaneState::OtherRepository
                }
            }
        }
    }

    /// The host lane is held by this repository's own live lane, as a
    /// lane that could not take it judges before giving up: held, naming
    /// this repository and a live process other than this one, on two
    /// probes [`TRASH_CATCHUP_OWN_RECHECK`] apart, so neither a probe's
    /// momentary take nor a line left by a dead lane passes.
    pub(super) fn checkout_trash_catchup_own_lane_live(&self, host_dir: &Path) -> bool {
        let path = host_dir.join(TRASH_CATCHUP_LOCK_FILE);
        let own_live = || match crate::checkout_trash::probe_catchup_lane_lock(&path) {
            crate::checkout_trash::CatchupLaneProbe::Held(Some(holder)) => {
                holder.alive()
                    && holder.pid != i64::from(std::process::id())
                    && holder
                        .repository
                        .as_deref()
                        .is_some_and(|repository| self.is_this_repository(repository))
            }
            _ => false,
        };
        own_live() && {
            std::thread::sleep(TRASH_CATCHUP_OWN_RECHECK);
            own_live()
        }
    }
}
