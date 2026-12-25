//! Visiting the markers of one checkout key.

use super::*;

impl Run<'_, '_> {
    pub(super) fn key(
        &mut self,
        key: &str,
        parts: &KeyParts,
        gathered: &HashMap<PathBuf, (ArtifactUseMarker, Evidence)>,
    ) {
        let init_path = self.runtime_dir.join(format!("{key}.init.lock"));
        let lock_path = self.runtime_dir.join(format!("{key}.lock"));
        let marker_dir = self.runtime_dir.join(format!("{key}.markers"));

        // Both locks, exclusively, without waiting. A held lock is a live
        // producer or an initializer: the key is in use, not a failure.
        let init = match self.try_lock(&init_path, parts.init) {
            LockTry::Held => return,
            LockTry::Failed => return,
            LockTry::Absent => None,
            LockTry::Got(lock) => Some(lock),
        };
        let lock = match self.try_lock(&lock_path, parts.lock) {
            LockTry::Held | LockTry::Failed => return,
            LockTry::Absent => None,
            LockTry::Got(lock) => Some(lock),
        };

        let inventory = match read_markers(&marker_dir, key) {
            Ok(inventory) => inventory,
            Err(_) => {
                self.report.failed += 1;
                return;
            }
        };
        let (reads, unreadable) = match &inventory {
            MarkerInventory::Missing => (&[][..], 0),
            MarkerInventory::Read(reads, unreadable) => (reads.as_slice(), *unreadable),
            MarkerInventory::Blocked => {
                self.report.kept_unproven += 1;
                return;
            }
        };
        self.report.kept_unproven += unreadable as u64;

        let (resolved, volume, presence) = self.locate(key, reads);
        if matches!(presence, Some(CheckoutPresence::VolumeAbsent)) {
            self.report.kept_volume_absent += 1;
        }

        // A layout of an existing checkout whose lock has no marker
        // directory: every admission refuses it ("marker directory is
        // missing for an existing lock"), which is a deliberate fail-closed
        // signal that markers may have been lost. Both locks are held, so no
        // producer exists and nobody is initializing, but that alone does not
        // say the checkout is idle (the lock file's mtime proves nothing:
        // locking never updates it). The directory is recreated only when
        // the process snapshot shows nothing using the checkout, or when the
        // owner is quiet (every session at the checkout idle for the park
        // window, or closed or cleaned) and the snapshot does not show it
        // in use. Otherwise the key is kept, as admission keeps it.
        if matches!(inventory, MarkerInventory::Missing)
            && lock.is_some()
            && init.is_some()
            && let Some(CheckoutPresence::Exists(_)) = presence
            && let Resolved::Path(path) = &resolved
        {
            let use_now = self.world.checkout_use(path);
            let proven = use_now == CheckoutUse::Clear
                || (use_now != CheckoutUse::InUse && self.world.owner_quiet(path));
            if proven {
                self.repair_layout(&marker_dir);
            } else {
                self.report.kept_repair_unproven += 1;
            }
            return;
        }

        let mut remaining = unreadable;
        for read in reads {
            if self.stop {
                remaining += 1;
                continue;
            }
            let class = marker_class_for(&read.marker, &resolved, presence.as_ref());
            if !self.marker(key, read, class, &resolved, &marker_dir, gathered) {
                remaining += 1;
            }
        }

        // The layout goes only when nothing is left in the marker directory
        // and the checkout is gone (or never named).
        if remaining > 0 || self.stop {
            return;
        }
        let Some(init) = init else {
            // Without the init lock a producer could be creating the layout.
            return;
        };
        let layout_removable = match &resolved {
            Resolved::Path(path) => {
                // Absent again now, under both locks, on a volume that is
                // present.
                !self.world.open_session_holds_key(key) && path_is_absent(path, &volume)
            }
            Resolved::Orphan => {
                !self.world.open_session_holds_key(key)
                    && layout_quiet(&marker_dir, &lock_path, self.limits.quiet)
            }
        };
        if layout_removable {
            self.remove_layout(&marker_dir, &lock_path, &init_path, lock, init);
        }
    }
}
