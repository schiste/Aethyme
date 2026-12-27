//! The pass that removes archives over the bound.

use super::*;

impl Broker {
    /// Measure this repository's recovery archives against the bound and
    /// remove the oldest fully landed ones while over it (see the module
    /// documentation). Never removes an archive holding unique work.
    pub(crate) fn enforce_recovery_archive_bound(&self, deadline: Instant) -> ArchiveBoundUsage {
        let _span = crate::phase_telemetry::span("recovery_archive_bound_pass");
        let scan_deadline = deadline.min(Instant::now() + ARCHIVE_BOUND_BUDGET);
        let bound_bytes = crate::auto_cleanup::recovery_archive_bound_bytes(self.main_root());
        #[cfg(test)]
        let bound_bytes = BOUND_BYTES_FOR_TEST
            .with(std::cell::Cell::get)
            .unwrap_or(bound_bytes);
        let mut usage = ArchiveBoundUsage {
            bound_bytes,
            observed_at_ms: crate::clock::epoch_ms(),
            ..ArchiveBoundUsage::default()
        };
        // What earlier passes left: sizes, deferred walks and proofs, and
        // where an interrupted listing stopped.
        let host_state = self
            .storage_context()
            .host_state_dir
            .clone()
            .or_else(|| crate::host_state::resolve_host_state_dir().map(|(path, _)| path));
        let repository = self.main_root().to_string_lossy().into_owned();
        let state_span = crate::phase_telemetry::span("recovery_archive_bound_state_read");
        let mut previous = host_state
            .as_deref()
            .map(|host| crate::storage_ledger::archive_bound_state(host, &repository))
            .unwrap_or_default();
        drop(state_span);
        // Listing and classifying read only directory entries, manifests
        // and session records: no archive content is read or hashed here.
        // The one archive about to be removed is fully proven, under the
        // lifecycle claim, in `evict_landed_archive`.
        let listing_span = crate::phase_telemetry::span("recovery_archive_bound_listing");
        let scan = match self.recovery_archive_listing(
            scan_deadline,
            previous.listing_cursor.as_deref().map(Path::new),
            // Archives with no size to count, and those whose size is too
            // old to rely on, are reached first.
            &|path: &Path| {
                let path = path.to_string_lossy();
                previous.unowned_sizes.get(&*path).map_or_else(
                    || previous.sizes.contains_key(&*path),
                    |unowned| unowned.fresh(pass_now_ms()),
                )
            },
        ) {
            Ok(scan) => scan,
            Err(error) => {
                usage.partial = true;
                crate::warn_unrecorded::<(), _>("scan recovery archives for the bound", Err(error));
                return usage;
            }
        };
        drop(listing_span);
        let mut stats = PassStats {
            listed: scan.owned.len() + scan.unowned.len(),
            skipped_by_budget: scan.skipped_by_budget,
            root_failures: scan.root_failures,
            listed_first: scan.listed_first,
            ..PassStats::default()
        };
        let mut state = ArchiveBoundState {
            listing_cursor: if scan.not_listed.is_empty() {
                None
            } else {
                scan.last_listed
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .or_else(|| previous.listing_cursor.clone())
            },
            ..ArchiveBoundState::default()
        };
        if scan.skipped_by_budget > 0 {
            usage.partial = true;
            stats.budget_stops += 1;
        }
        let pool_root = scan.pool_root.clone();
        // A pool seen before and absent now (unmounted, or its marker does
        // not match) may hold archives: nothing under it was listed. One in
        // which nothing is recorded is forgotten.
        let absent_pool = previous
            .pool_root
            .as_ref()
            .filter(|_| pool_root.is_none())
            .filter(|root| {
                previous
                    .sizes
                    .keys()
                    .chain(previous.unowned_sizes.keys())
                    .any(|path| Path::new(path).starts_with(root))
            })
            .map(PathBuf::from);
        state.pool_root = pool_root
            .as_ref()
            .map(|root| std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()))
            .or_else(|| absent_pool.clone())
            .map(|root| root.to_string_lossy().into_owned());
        stats.pool_absent = absent_pool.is_some();
        usage.pool.root = pool_root
            .as_ref()
            .map(|root| root.to_string_lossy().into_owned());
        usage.host_state.root = Some(scan.root.to_string_lossy().into_owned());
        let in_pool = |path: &Path| {
            pool_root
                .as_ref()
                .is_some_and(|root| path.starts_with(root))
        };
        // Archives placed on, or moved to, an adopted storage root
        // (`storage.toml` `[placement]`): expired by the storage worker, as
        // host state ones are.
        let storage_roots = scan.storage_roots.clone();
        usage.storage.root = storage_roots
            .first()
            .map(|root| root.to_string_lossy().into_owned());
        let in_storage = |path: &Path| storage_roots.iter().any(|root| path.starts_with(root));
        let key = |path: &Path| path.to_string_lossy().into_owned();

        // Sizing. A complete archive the broker owns never changes, so its
        // size, once walked, is kept (by path and creation time). Archives
        // not walked before are walked in listing order, the ones whose
        // walk ran out of budget last time after the others; a walk stopped
        // by the budget is retried next run, a failed one is not recorded.
        //
        // Archives the broker cannot vouch for are walked afresh whenever
        // reached (their content may change), the one tried longest ago
        // first, and are never removed. One whose walk does not complete
        // counts in the total with its last measured size, if any. An
        // archive directory that could not be listed is among them: what is
        // in it is unknown, and it keeps no size of its own.
        let sizing_span = crate::phase_telemetry::span("recovery_archive_bound_sizing");
        let size_now = pass_now_ms();
        let mut walks = scan
            .owned
            .into_iter()
            .map(|archive| {
                let deferred = previous
                    .size_deferred_at_ms
                    .get(&key(&archive.path))
                    .copied();
                (
                    walk_order(WalkKind::Owned { deferred }),
                    Walk::Owned(archive),
                )
            })
            .chain(
                scan.unowned
                    .into_iter()
                    .enumerate()
                    .map(|(index, (path, _))| {
                        let root_failure = index < scan.root_failures;
                        let earlier = previous
                            .unowned_sizes
                            .get(&key(&path))
                            .copied()
                            .unwrap_or_default();
                        let kind = if root_failure {
                            WalkKind::Root
                        } else {
                            WalkKind::Unowned {
                                tried: earlier.tried_at_ms,
                            }
                        };
                        (
                            walk_order(kind),
                            Walk::Unowned {
                                path,
                                root_failure,
                                earlier,
                            },
                        )
                    }),
            )
            .collect::<Vec<_>>();
        walks.sort_by_key(|(order, _)| *order);
        // Bytes of archives the broker cannot vouch for that this pass did
        // not walk. They count in the total and against the bound, but never
        // towards removing an archive: that size may be out of date.
        let mut unwalked_unowned_bytes = 0_u64;
        let mut sized = Vec::new();
        for (_, walk) in walks {
            match walk {
                Walk::Owned(archive) => {
                    let path_key = key(&archive.path);
                    previous.unowned_sizes.remove(&path_key);
                    if let Some(known) = previous
                        .sizes
                        .get(&path_key)
                        .filter(|known| known.created_at_ms == archive.created_at_ms)
                    {
                        stats.size_cached += 1;
                        state.sizes.insert(path_key, *known);
                        sized.push((archive, known.bytes));
                        continue;
                    }
                    // A size recorded for another archive at this path is
                    // not this one's: a later pass must not count it.
                    previous.sizes.remove(&path_key);
                    match walk_size(&archive.path, scan_deadline) {
                        SizeWalk::Measured(bytes) => {
                            stats.size_measured += 1;
                            state.sizes.insert(
                                path_key,
                                MeasuredArchiveSize {
                                    created_at_ms: archive.created_at_ms,
                                    bytes,
                                },
                            );
                            sized.push((archive, bytes));
                            continue;
                        }
                        SizeWalk::NotStarted => stats.size_skipped_by_budget += 1,
                        SizeWalk::OutOfBudget => {
                            // Only one that was tried: the others go first
                            // next time.
                            stats.size_skipped_by_budget += 1;
                            state.size_deferred_at_ms.insert(path_key, size_now);
                        }
                        SizeWalk::Failed => stats.size_failed += 1,
                    }
                    stats.size_unknown += 1;
                    usage.partial = true;
                }
                Walk::Unowned {
                    path,
                    root_failure,
                    earlier,
                } => {
                    let mut record = earlier;
                    let walked = walk_size(&path, scan_deadline);
                    if !matches!(walked, SizeWalk::NotStarted) {
                        record.tried_at_ms = size_now;
                    }
                    let complete = matches!(walked, SizeWalk::Measured(_));
                    match walked {
                        SizeWalk::Measured(bytes) => {
                            stats.size_measured += 1;
                            record.bytes = Some(bytes);
                            record.measured_at_ms = size_now;
                        }
                        SizeWalk::NotStarted | SizeWalk::OutOfBudget => {
                            stats.size_skipped_by_budget += 1;
                            usage.partial = true;
                        }
                        SizeWalk::Failed => {
                            stats.size_failed += 1;
                            usage.partial = true;
                            if !root_failure && plainly_missing(&path) {
                                // Removed since it was listed.
                                previous.unowned_sizes.remove(&key(&path));
                                previous.sizes.remove(&key(&path));
                                continue;
                            }
                            record.measured_at_ms = 0;
                        }
                    }
                    if let Some(bytes) = record.bytes {
                        let location = if in_pool(&path) {
                            &mut usage.pool
                        } else if in_storage(&path) {
                            &mut usage.storage
                        } else {
                            &mut usage.host_state
                        };
                        location.archives += 1;
                        location.bytes = location.bytes.saturating_add(bytes);
                        if !complete {
                            stats.walk_fell_back += 1;
                            unwalked_unowned_bytes = unwalked_unowned_bytes.saturating_add(bytes);
                            if !record.fresh(size_now) {
                                stats.size_stale += 1;
                            }
                        }
                    } else if !root_failure {
                        stats.size_unknown += 1;
                    }
                    if !root_failure {
                        state.unowned_sizes.insert(key(&path), record);
                    }
                }
            }
        }
        // Archives this listing did not reach count with the size an
        // earlier pass measured, so a long listing does not hide them from
        // the total; they are not candidates this pass. A size walked while
        // the broker could not vouch for the archive is the more recent one
        // (it is forgotten once the archive is listed as the broker's).
        for path in &scan.not_listed {
            let path_key = key(path);
            let mut earlier = None;
            if let Some(known) = previous.sizes.get(&path_key) {
                state.sizes.insert(path_key.clone(), *known);
                earlier = Some(known.bytes);
            }
            if let Some(unowned) = previous.unowned_sizes.get(&path_key) {
                state.unowned_sizes.insert(path_key, *unowned);
                earlier = unowned.bytes;
                if let Some(bytes) = unowned.bytes {
                    unwalked_unowned_bytes = unwalked_unowned_bytes.saturating_add(bytes);
                    if !unowned.fresh(size_now) {
                        stats.size_stale += 1;
                    }
                }
            }
            let Some(bytes) = earlier else {
                stats.size_unknown += 1;
                continue;
            };
            stats.counted_from_earlier_size += 1;
            let location = if in_pool(path) {
                &mut usage.pool
            } else if in_storage(path) {
                &mut usage.storage
            } else {
                &mut usage.host_state
            };
            location.archives += 1;
            location.bytes = location.bytes.saturating_add(bytes);
        }
        // A pass whose rotation listed nothing while archives wait made no
        // progress: it stays due, so waiting an interval always moves the
        // cursor.
        let stalled = scan.last_listed.is_none() && !scan.not_listed.is_empty();
        let reachable_known =
            stats.size_unknown == 0 && stats.size_stale == 0 && scan.root_failures == 0 && !stalled;
        usage.total_known = reachable_known && !stats.pool_absent;
        // Measuring again at once cannot bring an absent pool back: alone,
        // it waits for the interval.
        usage.only_pool_absent = reachable_known && stats.pool_absent;
        stats.total_known = usage.total_known;
        stats.total_from_earlier_sizes =
            usage.total_known && stats.counted_from_earlier_size + stats.walk_fell_back > 0;
        if stats.size_skipped_by_budget > 0 {
            stats.budget_stops += 1;
        }
        drop(sizing_span);

        let now = pass_now_ms();
        let retention_days = crate::retention::load_retention_policy(self.main_root())
            .map_or(90, |policy| policy.recovery_archive_days);
        let mut measured = Vec::new();
        for (archive, bytes) in sized {
            let location = if in_pool(&archive.path) {
                &mut usage.pool
            } else if in_storage(&archive.path) {
                &mut usage.storage
            } else {
                &mut usage.host_state
            };
            location.archives += 1;
            location.bytes = location.bytes.saturating_add(bytes);
            let minimum_age_ms = archive
                .minimum_archive_retention_ms
                .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS);
            let old_enough = now
                .checked_sub(archive.created_at_ms)
                .and_then(|age| u64::try_from(age).ok())
                .is_some_and(|age| age >= minimum_age_ms);
            // An owner's keep marker (`storage keep-archive`) exempts it, as
            // it does from the storage worker's expiry.
            let kept = crate::storage_ledger::keep_marker(&archive.path).exists();
            if kept {
                crate::phase_telemetry::add("recovery_archive_bound_kept_by_owner", Duration::ZERO);
            }
            // Uncommitted content (and older formats that do not say what
            // they hold) is never landed: no Git check needed to refuse it.
            let candidate = !kept && old_enough && !archive.holds_uncommitted;
            // Host state archives keep expiring through the storage worker
            // (with its notice week); pool ones are this lane's.
            let aged_out = in_pool(&archive.path)
                && retention_days > 0
                && now.saturating_sub(archive.created_at_ms)
                    >= i64::from(retention_days).saturating_mul(86_400_000);
            let landed = archive_never_lands(&archive).then_some(false);
            measured.push(Measured {
                archive,
                bytes,
                candidate,
                aged_out,
                landed,
            });
        }
        let mut total = usage
            .pool
            .bytes
            .saturating_add(usage.host_state.bytes)
            .saturating_add(usage.storage.bytes);

        // Eviction, with its own budget: oldest first, an archive whose
        // last proof ran out of budget or failed is passed over until its
        // retry is due, then tried first with the whole budget.
        let evict_span = crate::phase_telemetry::span("recovery_archive_bound_eviction");
        let evict_deadline = deadline.min(Instant::now() + ARCHIVE_EVICTION_BUDGET);
        measured.sort_by_key(|entry| (entry.archive.created_at_ms, entry.archive.session_id));
        let order = eviction_order(
            &measured
                .iter()
                .map(|entry| {
                    (
                        entry.candidate,
                        previous
                            .proof_deferred_at_ms
                            .get(&key(&entry.archive.path))
                            .map(|at| (now.saturating_sub(*at) >= PROOF_RETRY_AFTER_MS, *at)),
                    )
                })
                .collect::<Vec<_>>(),
        );
        for entry in &measured {
            let path_key = key(&entry.archive.path);
            if let Some(at) = previous.proof_deferred_at_ms.get(&path_key) {
                // Carried over until retried (or the archive is gone).
                state.proof_deferred_at_ms.insert(path_key, *at);
            }
        }
        stats.proof_deferred_skipped = measured
            .iter()
            .enumerate()
            .filter(|(index, entry)| {
                entry.candidate
                    && !order.contains(index)
                    && previous
                        .proof_deferred_at_ms
                        .contains_key(&key(&entry.archive.path))
            })
            .count();
        let mut removed = vec![false; measured.len()];
        for (position, &index) in order.iter().enumerate() {
            if Instant::now() >= evict_deadline || eviction_stopped_for_test(usage.evicted) {
                stats.budget_stops += 1;
                // Only a pass that removed something: aged archives that
                // never land would otherwise keep it due for ever.
                usage.eviction_unfinished = usage.evicted > 0
                    && order[position..].iter().any(|&left| {
                        measured[left].aged_out && measured[left].landed != Some(false)
                    });
                break;
            }
            let needed = measured[index].aged_out
                || (usage.bound_bytes > 0
                    && total.saturating_sub(unwalked_unowned_bytes) > usage.bound_bytes);
            if !needed {
                continue;
            }
            let landed = match measured[index].landed {
                Some(landed) => landed,
                None => {
                    stats.landing_checks += 1;
                    let landed = self.recovery_archive_landed(&measured[index].archive);
                    measured[index].landed = Some(landed);
                    landed
                }
            };
            if !landed {
                continue;
            }
            let entry = &measured[index];
            let path_key = key(&entry.archive.path);
            let retry = state.proof_deferred_at_ms.remove(&path_key).is_some();
            if retry {
                stats.proof_retries += 1;
            }
            #[cfg(test)]
            let evict_deadline = if EXPIRED_PROOFS_FOR_TEST.with(|left| {
                let expired = left.get() > 0;
                left.set(left.get().saturating_sub(1));
                expired
            }) {
                Instant::now()
            } else {
                evict_deadline
            };
            stats.proofs += 1;
            let started = Instant::now();
            let outcome = self.evict_landed_archive(&entry.archive, evict_deadline);
            let elapsed = started.elapsed();
            stats.proof_ms = stats
                .proof_ms
                .saturating_add(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
            crate::phase_telemetry::add("recovery_archive_bound_evict_proof", elapsed);
            match outcome {
                Ok(()) => {
                    removed[index] = true;
                    stats.evicted += 1;
                    total = total.saturating_sub(entry.bytes);
                    usage.evicted += 1;
                    usage.evicted_bytes = usage.evicted_bytes.saturating_add(entry.bytes);
                    let location = if in_pool(&entry.archive.path) {
                        &mut usage.pool
                    } else if in_storage(&entry.archive.path) {
                        &mut usage.storage
                    } else {
                        &mut usage.host_state
                    };
                    location.archives = location.archives.saturating_sub(1);
                    location.bytes = location.bytes.saturating_sub(entry.bytes);
                    state.sizes.remove(&path_key);
                    crate::phase_telemetry::add(
                        if entry.aged_out {
                            "recovery_archive_bound_expired"
                        } else {
                            "recovery_archive_bound_evicted"
                        },
                        Duration::ZERO,
                    );
                }
                Err(reason) => {
                    // Passed over until its retry is due, so it never holds
                    // back the archives behind it.
                    if Instant::now() >= evict_deadline {
                        stats.proof_timeouts += 1;
                        crate::phase_telemetry::add(
                            "recovery_archive_bound_proof_timeout",
                            Duration::ZERO,
                        );
                    } else {
                        stats.proof_failures += 1;
                        crate::phase_telemetry::add(
                            "recovery_archive_bound_evict_failed",
                            Duration::ZERO,
                        );
                        crate::warn_unrecorded::<(), _>(
                            "remove a landed recovery archive over the bound",
                            Err(reason),
                        );
                    }
                    state.proof_deferred_at_ms.insert(path_key, pass_now_ms());
                }
            }
        }
        usage.over_bound = usage.bound_bytes > 0 && total > usage.bound_bytes;
        if usage.over_bound {
            // Reuse the verdicts already reached; judge the rest only while
            // the eviction budget lasts.
            let mut unique = Vec::new();
            for (index, entry) in measured.iter_mut().enumerate() {
                if removed[index] {
                    continue;
                }
                let landed = match entry.landed {
                    Some(landed) => Some(landed),
                    None if archive_never_lands(&entry.archive) => Some(false),
                    None if Instant::now() < evict_deadline => {
                        stats.landing_checks += 1;
                        let landed = self.recovery_archive_landed(&entry.archive);
                        entry.landed = Some(landed);
                        Some(landed)
                    }
                    None => None,
                };
                match landed {
                    Some(false) => unique.push(entry.archive.session_id),
                    Some(true) => {}
                    None => {
                        stats.landing_unjudged += 1;
                        usage.partial = true;
                    }
                }
            }
            usage.unique_kept_over_bound = unique.len();
            usage.unique_kept_sessions = unique.into_iter().take(UNIQUE_SESSIONS_NAMED).collect();
            crate::phase_telemetry::add("recovery_archive_bound_over", Duration::ZERO);
        } else {
            crate::phase_telemetry::add("recovery_archive_bound_within", Duration::ZERO);
        }
        drop(evict_span);
        // Keep what earlier passes learned about archives this pass did not
        // reach, while they are still there. A size this pass already holds
        // (listed now, or counted from the earlier size) needs no `lstat`:
        // keeping it changes nothing, and asking for each of 2,373 archives
        // took about 70 s of one pass on the busiest repository.
        let carry_span = crate::phase_telemetry::span("recovery_archive_bound_state_carry");
        // Only a path plainly missing is dropped, and none of an absent pool.
        let still_there = |path: &str| {
            absent_pool
                .as_ref()
                .is_some_and(|root| Path::new(path).starts_with(root))
                || !plainly_missing(Path::new(path))
        };
        for (path, known) in previous.sizes {
            if !state.sizes.contains_key(&path) && still_there(&path) {
                state.sizes.insert(path, known);
            }
        }
        for (path, known) in previous.unowned_sizes {
            if !state.unowned_sizes.contains_key(&path) && still_there(&path) {
                state.unowned_sizes.insert(path, known);
            }
        }
        for (path, at) in previous.size_deferred_at_ms {
            if !state.sizes.contains_key(&path) && std::fs::symlink_metadata(&path).is_ok() {
                state.size_deferred_at_ms.entry(path).or_insert(at);
            }
        }
        for (path, at) in previous.proof_deferred_at_ms {
            if !measured
                .iter()
                .any(|entry| key(&entry.archive.path) == path)
                && std::fs::symlink_metadata(&path).is_ok()
            {
                state.proof_deferred_at_ms.entry(path).or_insert(at);
            }
        }
        if let Some(host) = host_state.as_deref() {
            crate::warn_unrecorded(
                "record the recovery archive bound state",
                crate::storage_ledger::record_archive_bound_state(host, &repository, &state),
            );
        }
        drop(carry_span);
        stats.record();
        crate::phase_telemetry::attach(
            "recovery_archive_bound",
            serde_json::json!({
                "bound_bytes": usage.bound_bytes,
                "pool": usage.pool,
                "host_state": usage.host_state,
                "storage": usage.storage,
                "evicted": usage.evicted,
                "evicted_bytes": usage.evicted_bytes,
                "over_bound": usage.over_bound,
                "unique_kept_over_bound": usage.unique_kept_over_bound,
                "partial": usage.partial,
                "total_known": usage.total_known,
                "only_pool_absent": usage.only_pool_absent,
                "eviction_unfinished": usage.eviction_unfinished,
            }),
        );
        usage
    }
}
