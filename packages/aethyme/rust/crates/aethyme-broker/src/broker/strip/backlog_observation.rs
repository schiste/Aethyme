//! Observing the backlog and the progress of stripping.

use super::*;

impl Broker {
    /// Count checkout folders from the broker's records and the pool
    /// listings (no call per recorded session, no path resolution), then,
    /// when `count_regenerable`, one `lstat` per top-level catalogued name
    /// of a closed folder until `deadline`; no byte walk. A folder counts as
    /// closed when no open session records its exact path. Folders of a
    /// pool that could not be listed are not counted (`regenerable_partial`).
    pub(super) fn observe_checkout_backlog(
        &self,
        listing: &mut PoolListing,
        live: &[Session],
        closed: &[Session],
        open_paths: &BTreeSet<String>,
        deadline: Instant,
        count_regenerable: bool,
    ) -> CheckoutBacklog {
        let _span = crate::phase_telemetry::span("checkout_strip_backlog");
        #[cfg(test)]
        BEFORE_BACKLOG.with(|cell| {
            if let Some(hook) = cell.borrow_mut().as_mut() {
                hook();
            }
        });
        let mut backlog = CheckoutBacklog {
            observed_at_ms: crate::clock::epoch_ms(),
            ..CheckoutBacklog::default()
        };
        let mut folders = BTreeSet::new();
        let mut tombstones = BTreeSet::new();
        // The tombstone set barely changes between runs (136 to 141 on the
        // busiest repository), and the full check reads each one's
        // directory and note: 82 to 89 s of census in runs whose disk was
        // busy. A folder whose identity matches the last census is judged
        // from one `lstat` of the folder.
        let remembered: BTreeMap<String, (u64, u64, u64)> =
            self.meta_json(CHECKOUT_BACKLOG_TOMBSTONES_KEY);
        let mut seen_tombstones: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
        let folder_census = crate::phase_telemetry::span("checkout_strip_backlog_folders");
        for session in live.iter().chain(closed.iter()) {
            if folders.contains(session.worktree_path.as_str())
                || tombstones.contains(session.worktree_path.as_str())
            {
                continue;
            }
            match listing.exists(&session.worktree_path, deadline) {
                // A retired checkout's tombstone is no checkout folder (nor
                // a closed one). Only a path no open session records can
                // hold one, and one `lstat` of its note rules most folders
                // out before the full check.
                Some(true)
                    if !open_paths.contains(session.worktree_path.as_str())
                        && backlog_tombstone(
                            &session.worktree_path,
                            &remembered,
                            &mut seen_tombstones,
                        ) =>
                {
                    tombstones.insert(session.worktree_path.as_str());
                    crate::phase_telemetry::add("checkout_strip_backlog_tombstone", Duration::ZERO);
                }
                Some(true) => {
                    folders.insert(session.worktree_path.as_str());
                }
                Some(false) => {}
                None => backlog.regenerable_partial = true,
            }
        }
        drop(folder_census);
        // A census cut short by an unavailable listing keeps what it could
        // not see; one that saw everything replaces the memory.
        if seen_tombstones != remembered {
            let keep_unseen = backlog.regenerable_partial;
            crate::warn_unrecorded(
                "remember the backlog's tombstones",
                self.update_meta_json(
                    CHECKOUT_BACKLOG_TOMBSTONES_KEY,
                    |stored: &mut BTreeMap<String, (u64, u64, u64)>| {
                        if !keep_unseen {
                            stored.clear();
                        }
                        stored.extend(seen_tombstones.clone());
                    },
                ),
            );
        }
        backlog.folders = folders.len();
        let closed_folders = closed
            .iter()
            .map(|session| session.worktree_path.as_str())
            .filter(|path| folders.contains(path) && !open_paths.contains(*path))
            .collect::<BTreeSet<_>>();
        backlog.closed_folders = closed_folders.len();
        if !count_regenerable {
            backlog.regenerable_partial = true;
            crate::phase_telemetry::add("checkout_strip_backlog_deferred", Duration::ZERO);
            return backlog;
        }
        let _regenerable = crate::phase_telemetry::span("checkout_strip_backlog_regenerable");
        for path in closed_folders {
            if Instant::now() >= deadline {
                backlog.regenerable_partial = true;
                crate::phase_telemetry::add("checkout_strip_backlog_partial", Duration::ZERO);
                break;
            }
            if crate::artifact_catalog::CATALOG
                .iter()
                .filter(|kind| kind.unattended)
                .any(|kind| {
                    std::fs::symlink_metadata(Path::new(path).join(kind.name)).is_ok_and(
                        |metadata| metadata.is_dir() && !metadata.file_type().is_symlink(),
                    )
                })
            {
                backlog.closed_with_regenerable += 1;
            }
        }
        backlog
    }

    /// The strip progress after `report`'s run, from `previous`.
    pub(crate) fn next_checkout_strip_progress(
        &self,
        previous: &CheckoutStripProgress,
        report: &super::super::retire::CheckoutRetirementReport,
    ) -> CheckoutStripProgress {
        let strip = &report.strip;
        let now_ms = crate::clock::epoch_ms();
        let today = now_ms.div_euclid(DAY_MS);
        let mut days = previous.days.clone();
        let day = days.entry(today).or_default();
        if let Ok(closed) = self.store_ref().count_sessions_closed_since(today * DAY_MS) {
            day.sessions_closed = closed;
        }
        if let Ok(created) = self
            .store_ref()
            .count_sessions_created_since(today * DAY_MS)
        {
            day.sessions_created = created;
        }
        day.cleaned_leftovers_retired = day
            .cleaned_leftovers_retired
            .saturating_add(report.retired_cleaned_leftovers);
        day.checkouts_retired = day.checkouts_retired.saturating_add(report.retired_clean);
        day.checkouts_stripped = day
            .checkouts_stripped
            .saturating_add(strip.checkouts_stripped);
        day.directories_stripped = day
            .directories_stripped
            .saturating_add(strip.directories_stripped)
            .saturating_add(report.idle_strip.strip.directories_stripped);
        day.idle_checkouts_stripped = day
            .idle_checkouts_stripped
            .saturating_add(report.idle_strip.strip.checkouts_stripped);
        day.bytes_freed = day.bytes_freed.saturating_add(report.trash.stripped_bytes);
        while days.len() > STRIP_DAYS_KEPT {
            days.pop_first();
        }
        let declared = crate::auto_cleanup::effective_venv_markers(self.main_root());
        let mut venv_unexpected = previous.venv_unexpected.clone();
        for name in &strip.venv_unexpected {
            venv_unexpected.insert(name.clone(), now_ms);
        }
        venv_unexpected.retain(|name, seen| {
            now_ms.saturating_sub(*seen) < VENV_UNEXPECTED_KEPT_MS && !declared.contains(name)
        });
        while venv_unexpected.len() > VENV_UNEXPECTED_NAMES_MAX {
            let Some(oldest) = venv_unexpected
                .iter()
                .min_by_key(|(_, seen)| **seen)
                .map(|(name, _)| name.clone())
            else {
                break;
            };
            venv_unexpected.remove(&oldest);
        }
        let backlog = if strip.backlog.observed_at_ms > 0 {
            strip.backlog.clone()
        } else {
            previous.backlog.clone()
        };
        CheckoutStripProgress {
            last_checkouts_examined: strip.checkouts_examined,
            last_checkouts_stripped: strip.checkouts_stripped,
            last_directories_stripped: strip.directories_stripped,
            last_refused: strip.refused.clone(),
            last_phase_ms: BTreeMap::from([
                ("folder_listing".to_string(), strip.folder_listing_ms),
                ("discover".to_string(), strip.discover_ms),
                ("prove".to_string(), strip.prove_ms),
                ("move".to_string(), strip.move_ms),
            ]),
            backlog,
            bytes_freed_total: previous
                .bytes_freed_total
                .saturating_add(report.trash.stripped_bytes),
            days,
            venv_unexpected,
            idle_backlog: report.idle_strip.idle_backlog,
            last_idle_checkouts_stripped: report.idle_strip.strip.checkouts_stripped,
        }
    }

    /// The strip progress the last retirement run recorded.
    #[cfg(test)]
    pub(crate) fn checkout_strip_progress(&self) -> CheckoutStripProgress {
        self.checkout_retirement_progress().strip
    }
}
