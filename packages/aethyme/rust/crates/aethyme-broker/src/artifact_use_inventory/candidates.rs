//! Which marker files a pass may look at and remove.

use super::*;

impl Run<'_, '_> {
    /// The pacer's go-ahead for a key that has `files` files to delete,
    /// asked before the key's locks are taken (it may sleep): one permit per
    /// planned file, never more than the cap leaves room for. Plans and the
    /// retirement hook never wait. `false` ends the pass at this key.
    pub(super) fn go_ahead(&mut self, files: u64) -> bool {
        if !self.limits.apply {
            return true;
        }
        let room = (self.limits.removal_cap as u64).saturating_sub(self.report.files_removed);
        if room == 0 {
            self.report.capped = true;
            self.stop = true;
            return false;
        }
        for _ in 0..files.min(room) {
            if !(self.pacing.before)(self.limits.deadline) {
                self.report.paced_stop = true;
                self.report.capped = true;
                self.stop = true;
                return false;
            }
            self.permits += 1;
        }
        true
    }

    /// How many files this key would lose, read with no lock held: the
    /// markers the rules remove, plus the layout's files when every marker
    /// goes and the checkout is gone (or never named). A guide for the
    /// pacer, never an authority: the removal itself is decided again under
    /// the locks.
    pub(super) fn candidate_files(
        &self,
        key: &str,
        parts: &KeyParts,
        gathered: &HashMap<PathBuf, (ArtifactUseMarker, Evidence)>,
    ) -> u64 {
        let marker_dir = self.runtime_dir.join(format!("{key}.markers"));
        let lock_path = self.runtime_dir.join(format!("{key}.lock"));
        let Ok(inventory) = read_markers(&marker_dir, key) else {
            return 0;
        };
        let (reads, unreadable) = match &inventory {
            MarkerInventory::Missing => (&[][..], 0),
            MarkerInventory::Read(reads, unreadable) => (reads.as_slice(), *unreadable),
            MarkerInventory::Blocked => return 0,
        };
        let (resolved, volume, presence) = self.locate(key, reads);
        let mut files = 0_u64;
        let mut remaining = unreadable;
        for read in reads {
            let class = marker_class_for(&read.marker, &resolved, presence.as_ref());
            let checkout = match &resolved {
                Resolved::Path(path) => Some(path.as_path()),
                Resolved::Orphan => None,
            };
            let evidence = gathered
                .get(&read.path)
                .filter(|(marker, _)| *marker == read.marker)
                .map(|(_, evidence)| *evidence);
            let decision = decide(
                &read.marker,
                class,
                &read.path,
                checkout,
                self.world,
                self.limits,
                evidence,
            );
            if matches!(decision, Decision::Remove(_)) {
                files += 1;
            } else {
                remaining += 1;
            }
        }
        if remaining == 0 && parts.init && !self.world.open_session_holds_key(key) {
            let removable = match &resolved {
                Resolved::Path(path) => path_is_absent(path, &volume),
                Resolved::Orphan => layout_quiet(&marker_dir, &lock_path, self.limits.quiet),
            };
            if removable {
                files += u64::from(parts.markers) + u64::from(parts.lock) + 1;
            }
        }
        files
    }

    /// The checkout a key names, the volume evidence for it and what is at
    /// its path now.
    pub(super) fn locate(
        &self,
        key: &str,
        reads: &[MarkerRead],
    ) -> (Resolved, VolumeEvidence, Option<CheckoutPresence>) {
        let resolved = match reads.first() {
            Some(first) => Resolved::Path(PathBuf::from(&first.marker.checkout_root)),
            None => match self.world.session_path_for_key(key) {
                Some(path) => Resolved::Path(path),
                None => Resolved::Orphan,
            },
        };
        let volume = self.volume_evidence(key, reads);
        let presence = match &resolved {
            Resolved::Path(path) => Some(checkout_presence(path, &volume)),
            Resolved::Orphan => None,
        };
        (resolved, volume, presence)
    }

    /// May `files` more files be removed under the locks? A plan always
    /// may; an applied pass respects the cap and the permits the pacer
    /// granted for this key. Never waits: the pacer was asked before the
    /// locks were taken. A removal the plan did not foresee (a checkout
    /// retired or a producer dead since the plan was read) is refused and
    /// stops the pass at this key, which the next pass plans afresh.
    pub(super) fn may_remove(&mut self, files: u64) -> bool {
        if !self.limits.apply {
            return true;
        }
        if self.report.files_removed + files > self.limits.removal_cap as u64 {
            self.report.capped = true;
            self.stop = true;
            return false;
        }
        if self.key_removed + files > self.permits {
            crate::phase_telemetry::add(
                "artifact_use_reconcile_unplanned_removal_refused",
                Duration::ZERO,
            );
            self.report.capped = true;
            self.stop = true;
            return false;
        }
        true
    }
}
