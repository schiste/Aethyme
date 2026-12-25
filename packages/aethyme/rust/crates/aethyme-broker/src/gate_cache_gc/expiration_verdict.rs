//! Which gate caches are expired and which are kept.

use super::*;

pub(super) fn inspect_with_expiration(
    main_root: &Path,
    location: &GateCacheLocation,
    parameters: InspectParameters<'_>,
    mut expired: impl FnMut() -> bool,
) -> (
    Option<GcGateCacheInventory>,
    Vec<GcGateCacheCandidate>,
    bool,
) {
    let InspectParameters {
        rule,
        age,
        scan,
        records,
        entry_budget,
        deadline,
    } = parameters;
    let KeepRule {
        budget_bytes,
        include_active,
        configured_keys,
    } = rule;
    if expired() {
        return (None, Vec::new(), false);
    }
    let Some(mut holders) =
        crate::gates::running_gate_evidence_until(main_root, &mut expired, entry_budget)
    else {
        return (None, Vec::new(), false);
    };
    let leases = if entry_budget.is_some() {
        match cache_leases_until(location, &mut expired) {
            Ok(Some(leases)) => leases,
            Ok(None) => return (None, Vec::new(), false),
            Err(error) => {
                holders.push(format!(
                    "the host resource registry cannot be read, so no lease can be ruled out: {error}"
                ));
                Default::default()
            }
        }
    } else {
        match cache_leases(location) {
            Ok(leases) => leases,
            Err(error) => {
                holders.push(format!(
                    "the host resource registry cannot be read, so no lease can be ruled out: {error}"
                ));
                Default::default()
            }
        }
    };
    if expired() {
        return (None, Vec::new(), false);
    }

    let mut entries = Vec::new();
    let mut entries_examined = 0_usize;
    match std::fs::read_dir(&location.root) {
        Ok(children) => {
            for child in children {
                if expired() || entry_budget.is_some_and(|budget| entries_examined >= budget) {
                    return (None, Vec::new(), false);
                }
                let Ok(child) = child else {
                    if entry_budget.is_some() {
                        return (None, Vec::new(), false);
                    }
                    continue;
                };
                entries_examined = entries_examined.saturating_add(1);
                let path = child.path();
                // Never follow a link out of the cache root, and ignore files.
                if expired() {
                    return (None, Vec::new(), false);
                }
                let is_directory = cache_directory_status(
                    std::fs::symlink_metadata(&path),
                    entry_budget.is_some(),
                );
                if expired() {
                    return (None, Vec::new(), false);
                }
                match is_directory {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(()) => return (None, Vec::new(), false),
                }
                let entry = child.file_name().to_string_lossy().into_owned();
                let retired = retired_rotation(&entry).map(|(key, pid)| (key.to_string(), pid));
                let cache_key = retired
                    .as_ref()
                    .map_or_else(|| entry.clone(), |(key, _)| key.clone());
                let key = path.to_string_lossy().into_owned();
                // A fresh measurement by the storage worker costs nothing to
                // read, so the deadline is not spent walking it again.
                let ledger_size = scan
                    .measures()
                    .then(|| {
                        crate::storage_ledger::fresh_gate_cache_size(
                            &path,
                            std::time::Duration::from_secs(60 * 60),
                        )
                    })
                    .flatten();
                let (estimated_bytes, estimated_inodes) =
                    if let Some((bytes, measured_at)) = ledger_size {
                        records.record(&key, bytes, measured_at);
                        (Some(bytes), None)
                    } else if scan.measures() {
                        let measured = match deadline {
                            Some(deadline) => {
                                crate::disk_headroom::directory_usage_bounded(&path, deadline)
                            }
                            None => {
                                crate::disk_headroom::directory_usage_without_following_links(&path)
                                    .ok()
                            }
                        };
                        if let Some(usage) = measured {
                            records.record_usage(
                                &key,
                                usage.bytes,
                                Some(usage.inodes),
                                age.evaluated_at,
                            );
                        }
                        measured
                            .map(|usage| (Some(usage.bytes), Some(usage.inodes)))
                            .unwrap_or((None, None))
                    } else {
                        records
                            .get(&key)
                            .map(|record| (Some(record.bytes), record.inodes))
                            .unwrap_or((None, None))
                    };
                let last_used_at_ms = match last_used_at_ms_until(&path, &mut expired) {
                    Ok(value) => value,
                    Err(()) if entry_budget.is_some() => return (None, Vec::new(), false),
                    Err(()) => None,
                };
                let mut hold = Vec::new();
                if let Some((_, pid)) = &retired
                    && crate::broker::pid_alive(*pid)
                {
                    hold.push(format!(
                        "process {pid} is still rotating or removing this entry"
                    ));
                }
                if let Some(lease) = leases.get(&cache_key) {
                    hold.extend(lease.iter().cloned());
                }
                hold.extend(holders.iter().cloned());
                let (disposition, reason) = if !hold.is_empty() {
                    (GcGateCacheDisposition::Held, hold.join("; "))
                } else if estimated_bytes.is_none() || last_used_at_ms.is_none() {
                    (
                        GcGateCacheDisposition::Unmeasured,
                        "not sized on this pass; run `aethyme broker gc plan` to measure it".into(),
                    )
                } else if let Some((_, pid)) = &retired {
                    (
                        GcGateCacheDisposition::Reclaimable,
                        format!(
                            "a cache rotation by process {pid} was interrupted before it removed \
                         this directory; the process is gone and the rotation had already \
                         discarded it"
                        ),
                    )
                } else {
                    // Ranked against the budget below.
                    (GcGateCacheDisposition::WithinBudget, String::new())
                };
                entries.push(GcGateCacheEntry {
                    entry,
                    cache_key,
                    path: key,
                    estimated_bytes,
                    estimated_inodes,
                    last_used_at_ms,
                    // This age and its reason enter the reviewed GC digest;
                    // exact evaluation time stays on size records only.
                    age_days: last_used_at_ms.map(|at| days_between(age.age_anchor_ms, at)),
                    disposition,
                    reason,
                });
            }
        }
        Err(error) if entry_budget.is_some() && error.kind() == std::io::ErrorKind::NotFound => {
            match confirmed_absent_until(&location.root, &mut expired) {
                Some(true) => {}
                _ => return (None, Vec::new(), false),
            }
        }
        Err(_) if entry_budget.is_some() => return (None, Vec::new(), false),
        Err(_) => {}
    }
    if expired() {
        return (None, Vec::new(), false);
    }

    // The most recently used entry of each kind is the one the next gate of
    // that kind will open. Removing it frees nothing lasting -- the next gate
    // rebuilds it at the same size -- and turns that gate into a cold build.
    // So it is kept whatever the budget, unless the operator opts in.
    //
    // Which entry that is comes from the gate configuration first: a kind the
    // configuration names is active under the configured key, however its
    // modification times read -- a link created inside an old generation must
    // not make it look newer than the one gates actually open. Only a kind
    // the configuration does not name falls back to the most recent use.
    let mut newest = std::collections::BTreeMap::<String, (i64, String)>::new();
    let configured_kinds = configured_keys
        .iter()
        .map(|key| cache_kind(key).to_string())
        .collect::<std::collections::BTreeSet<_>>();
    for key in configured_keys {
        if expired() {
            return (None, Vec::new(), false);
        }
        if entries
            .iter()
            .any(|entry| entry.entry == *key && entry.last_used_at_ms.is_some())
        {
            newest.insert(cache_kind(key).to_string(), (i64::MAX, key.clone()));
        }
    }
    for entry in &entries {
        if expired() {
            return (None, Vec::new(), false);
        }
        if configured_kinds.contains(cache_kind(&entry.entry)) {
            continue;
        }
        let (Some(used), None) = (entry.last_used_at_ms, retired_rotation(&entry.entry)) else {
            continue;
        };
        let kind = cache_kind(&entry.entry).to_string();
        let candidate = (used, entry.entry.clone());
        newest
            .entry(kind)
            .and_modify(|current| {
                // Latest use wins; the higher name breaks a tie, so `-v3`
                // beats a `-v2` touched in the same instant.
                if (candidate.0, &candidate.1) > (current.0, &current.1) {
                    *current = candidate.clone();
                }
            })
            .or_insert(candidate);
    }
    for entry in &mut entries {
        if expired() {
            return (None, Vec::new(), false);
        }
        let is_newest = newest
            .get(cache_kind(&entry.entry))
            .is_some_and(|(_, name)| *name == entry.entry);
        if !is_newest || entry.disposition != GcGateCacheDisposition::WithinBudget {
            continue;
        }
        if include_active {
            entry.disposition = GcGateCacheDisposition::Reclaimable;
            entry.reason = format!(
                "the most recently used `{}` cache (used {} day(s) ago), proposed because --include-active-gate-cache was given; the next gate will rebuild it from scratch, at about the same size",
                cache_kind(&entry.entry),
                entry.age_days.unwrap_or(0)
            );
        } else {
            entry.disposition = GcGateCacheDisposition::Active;
            entry.reason = format!(
                "kept (active): the most recently used `{}` cache, which the next gate reuses; removing it frees nothing lasting and makes that gate rebuild from scratch. Pass --include-active-gate-cache to propose it anyway",
                cache_kind(&entry.entry)
            );
        }
    }

    // The budget covers only older, idle entries. Held and active entries are
    // outside it, so a gate running right now cannot push an idle entry out
    // of the budget by occupying it: what is kept for later is decided among
    // the entries nothing is using, by recency alone.
    let mut kept_bytes = 0_u64;
    if expired() {
        return (None, Vec::new(), false);
    }
    let mut ranked = entries
        .iter_mut()
        .filter(|entry| {
            entry.disposition == GcGateCacheDisposition::WithinBudget
                && retired_rotation(&entry.entry).is_none()
        })
        .collect::<Vec<_>>();
    if expired() {
        return (None, Vec::new(), false);
    }
    ranked.sort_by(|left, right| {
        right
            .last_used_at_ms
            .cmp(&left.last_used_at_ms)
            .then_with(|| left.entry.cmp(&right.entry))
    });
    // Strict LRU: once one entry does not fit, it and everything used less
    // recently are proposed, even an older entry small enough to squeeze in.
    let mut overflowed = false;
    for entry in ranked {
        if expired() {
            return (None, Vec::new(), false);
        }
        let bytes = entry.estimated_bytes.unwrap_or(0);
        if !overflowed && kept_bytes.saturating_add(bytes) <= budget_bytes {
            kept_bytes = kept_bytes.saturating_add(bytes);
            entry.reason = format!(
                "an older entry used {} day(s) ago that fits the {} byte budget for older \
                 gate caches; kept warm",
                entry.age_days.unwrap_or(0),
                budget_bytes
            );
        } else {
            overflowed = true;
            entry.disposition = GcGateCacheDisposition::Reclaimable;
            entry.reason = format!(
                "an older entry, least recently used ({} day(s) idle), beyond the {} byte \
                 budget for older gate caches, and no running gate holds it",
                entry.age_days.unwrap_or(0),
                budget_bytes
            );
        }
    }

    if expired() {
        return (None, Vec::new(), false);
    }
    entries.sort_by(|left, right| left.entry.cmp(&right.entry));
    let mut candidates = entries
        .iter()
        .filter(|entry| entry.disposition == GcGateCacheDisposition::Reclaimable)
        .map(|entry| GcGateCacheCandidate {
            entry: entry.entry.clone(),
            cache_key: entry.cache_key.clone(),
            path: entry.path.clone(),
            estimated_bytes: entry.estimated_bytes.unwrap_or(0),
            estimated_inodes: entry.estimated_inodes,
            last_used_at_ms: entry.last_used_at_ms.unwrap_or(0),
            age_days: entry.age_days.unwrap_or(0),
            reason: entry.reason.clone(),
        })
        .collect::<Vec<_>>();
    if expired() {
        return (None, Vec::new(), false);
    }
    // Interrupted rotations first -- they are already discarded, not a cache
    // anyone could reuse -- then least recently used, so a bounded apply
    // reaches the coldest bytes before the warmer ones.
    candidates.sort_by(|left, right| {
        let live = |candidate: &GcGateCacheCandidate| retired_rotation(&candidate.entry).is_none();
        live(left)
            .cmp(&live(right))
            .then_with(|| left.last_used_at_ms.cmp(&right.last_used_at_ms))
            .then_with(|| left.entry.cmp(&right.entry))
    });
    let sum = |disposition: GcGateCacheDisposition| {
        entries
            .iter()
            .filter(|entry| entry.disposition == disposition)
            .filter_map(|entry| entry.estimated_bytes)
            .fold(0_u64, u64::saturating_add)
    };
    let sum_known_inodes = |values: Vec<Option<u64>>| {
        values.into_iter().try_fold(0_u64, |total, count| {
            count.map(|count| total.saturating_add(count))
        })
    };
    let sum_inodes = |disposition: GcGateCacheDisposition| {
        sum_known_inodes(
            entries
                .iter()
                .filter(|entry| entry.disposition == disposition)
                .map(|entry| entry.estimated_inodes)
                .collect(),
        )
    };
    let inventory = GcGateCacheInventory {
        root: location.root.to_string_lossy().into_owned(),
        repository_key: location.repository_key.clone(),
        budget_bytes,
        total_bytes: entries
            .iter()
            .filter_map(|entry| entry.estimated_bytes)
            .fold(0_u64, u64::saturating_add),
        total_inodes: sum_known_inodes(
            entries.iter().map(|entry| entry.estimated_inodes).collect(),
        ),
        reclaimable_bytes: sum(GcGateCacheDisposition::Reclaimable),
        reclaimable_inodes: sum_inodes(GcGateCacheDisposition::Reclaimable),
        held_bytes: sum(GcGateCacheDisposition::Held),
        held_inodes: sum_inodes(GcGateCacheDisposition::Held),
        active_bytes: sum(GcGateCacheDisposition::Active),
        active_inodes: sum_inodes(GcGateCacheDisposition::Active),
        include_active,
        holders,
        entries,
    };
    (Some(inventory), candidates, true)
}
