//! The note a repository waiting for the host lane leaves.

use super::*;

impl Broker {
    pub(super) fn is_this_repository(&self, path: &Path) -> bool {
        let root = self.main_root();
        path == root
            || std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(root).ok())
                .is_some_and(|(path, root)| path == root)
    }

    /// Record that this repository's lane waits for the host lane
    /// ([`TRASH_CATCHUP_WAITER_FILE`]); the holder hands over between laps.
    pub(super) fn note_catchup_lane_waiter(&self, host_dir: &Path) {
        crate::warn_unrecorded(
            "note a waiting checkout trash catch-up lane",
            std::fs::write(
                host_dir.join(TRASH_CATCHUP_WAITER_FILE),
                format!("repository {}\n", self.main_root().display()),
            ),
        );
    }

    /// Whether a lane of another repository noted, within
    /// [`TRASH_CATCHUP_WAITER_FRESH`], that it waits for the host lane.
    pub(super) fn another_repository_waits_for_catchup_lane(&self, host_dir: &Path) -> bool {
        let path = host_dir.join(TRASH_CATCHUP_WAITER_FILE);
        let fresh = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age <= TRASH_CATCHUP_WAITER_FRESH);
        fresh
            && std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.strip_prefix("repository ").map(PathBuf::from))
                })
                .is_some_and(|waiter| !self.is_this_repository(&waiter))
    }

    /// Forget this repository's waiter note once its lane runs.
    pub(super) fn clear_own_catchup_lane_waiter(&self, host_dir: &Path) {
        let path = host_dir.join(TRASH_CATCHUP_WAITER_FILE);
        let own = std::fs::read_to_string(&path).ok().is_some_and(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("repository ").map(PathBuf::from))
                .is_some_and(|waiter| self.is_this_repository(&waiter))
        });
        if own {
            crate::warn_unrecorded(
                "forget this repository's checkout trash catch-up waiter note",
                std::fs::remove_file(path),
            );
        }
    }
}
