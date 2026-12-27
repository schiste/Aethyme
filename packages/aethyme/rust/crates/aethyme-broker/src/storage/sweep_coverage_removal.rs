//! The sweep of one preparation cache, which removes what is retired.

use super::*;

pub(super) fn sweep_preparation_cache_with_coverage_and_observer(
    cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    resource_db_path: &Path,
    deadline: std::time::Instant,
    coverage: (
        Option<PreparationCacheCoverageDeferral>,
        impl FnMut(std::time::Instant) -> Result<Vec<PathBuf>, StorageError>,
    ),
    before_mutation_observer: &mut impl FnMut() -> std::io::Result<()>,
) -> PreparationCacheSweepReport {
    let (coverage_deferral, mut discover_live_roots) = coverage;
    let mut removed = 0_usize;
    let mut bytes = 0_u64;
    let mut filesystem_entries_reclaimed = 0_usize;
    let mut complete = true;
    let mut coordinator = None;
    if let Some(binding) = root_binding
        && binding.validate().is_err()
    {
        return PreparationCacheSweepReport::incomplete_empty();
    }
    if !crate::preparation::preparation_cache_root_identity_matches(
        cache_root,
        expected_root_identity,
    ) {
        return PreparationCacheSweepReport::incomplete_empty();
    }
    let inventory = match crate::preparation::rotation_debt::inventory(
        cache_root,
        PREPARATION_ROTATION_DEBT_MAX_ENTRIES,
        deadline,
    ) {
        Ok(inventory) => inventory,
        Err(_) => return PreparationCacheSweepReport::incomplete_empty(),
    };
    complete &= inventory.complete;
    let mut blocked_repositories = inventory.blocked_repositories.clone();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let live_root_identity = match preparation_rotation_journal_root_identity(
        cache_root,
        expected_root_identity,
        deadline,
    ) {
        Ok(identity) => identity,
        Err(()) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
    };
    // Debts pending across a device renumber stay journaled under the saved
    // root identity; probing them under the live one would read Unknown and
    // keep the sweep from ever reaching their recovery.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let journal_root_identity = crate::preparation::rotation_debt::journal_root_identity_for_walk(
        resource_db_path,
        cache_root,
        live_root_identity.as_deref(),
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    match crate::preparation::rotation_journal::probe(
        resource_db_path,
        cache_root,
        journal_root_identity.as_deref(),
    ) {
        Ok(Some(crate::preparation::rotation_journal::JournalProbe::Unknown)) | Err(_) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
        Ok(Some(crate::preparation::rotation_journal::JournalProbe::NoDebt))
        | Ok(Some(crate::preparation::rotation_journal::JournalProbe::Pending))
        | Ok(None) => {}
    }

    // A debt witness is explicit authority for the original cache rotation.
    // Recover it under the same exclusive key as writers before the generic
    // liveness sweep sees either the repository directory or any old retired
    // tree. Each repository is independent, so a busy or malformed record
    // blocks only that repository while other cache keys can still progress.
    for repository in &inventory.repositories {
        if check_preparation_sweep_deadline(deadline).is_err() {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
        let grant = match acquire_preparation_cache_lease(
            &mut coordinator,
            resource_db_path,
            cache_root,
            repository,
            deadline,
        ) {
            Ok(grant) => grant,
            Err(PreparationCacheLeaseError::Busy) => {
                complete = false;
                continue;
            }
            Err(PreparationCacheLeaseError::Deadline) => {
                return preparation_cache_sweep_report(
                    removed,
                    bytes,
                    filesystem_entries_reclaimed,
                    false,
                );
            }
            Err(PreparationCacheLeaseError::Unavailable(_reason)) => {
                complete = false;
                continue;
            }
        };
        if root_binding.is_some_and(|binding| binding.validate().is_err()) {
            complete = false;
            if !release_preparation_cache_lease(&mut coordinator, &grant) {
                complete = false;
            }
            continue;
        }
        let recovery = crate::preparation::recover_rotation_debt_for_cache_sweep_with_binding(
            cache_root,
            expected_root_identity,
            resource_db_path,
            repository,
            root_binding,
            deadline,
        );
        let released = release_preparation_cache_lease(&mut coordinator, &grant);
        if !released {
            complete = false;
        }
        match recovery {
            Ok(progress) => {
                filesystem_entries_reclaimed =
                    filesystem_entries_reclaimed.saturating_add(progress.entries_reclaimed);
                bytes = bytes.saturating_add(progress.bytes_reclaimed);
                if progress.complete && (progress.found_debt || inventory.complete) {
                    blocked_repositories.remove(repository);
                    if progress.found_debt && progress.entries_reclaimed > 0 {
                        removed = removed.saturating_add(1);
                    }
                } else {
                    complete = false;
                }
            }
            Err(error) => {
                filesystem_entries_reclaimed =
                    filesystem_entries_reclaimed.saturating_add(error.progress.entries_reclaimed);
                bytes = bytes.saturating_add(error.progress.bytes_reclaimed);
                complete = false;
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut rotation_journal_lap: Option<PreparationRotationJournalLap> = None;
    let mut rotation_journal_lap_active = false;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let current_identity = match preparation_rotation_journal_root_identity(
            cache_root,
            expected_root_identity,
            deadline,
        ) {
            Ok(identity) if identity == live_root_identity => identity,
            _ => {
                return preparation_cache_sweep_report(
                    removed,
                    bytes,
                    filesystem_entries_reclaimed,
                    false,
                );
            }
        };
        // Recovery above may have finished the last debt saved under an old
        // identity and moved the root row on, so route the walk again.
        let walk_identity = crate::preparation::rotation_debt::journal_root_identity_for_walk(
            resource_db_path,
            cache_root,
            current_identity.as_deref(),
        );
        let signal = match crate::preparation::rotation_journal::probe(
            resource_db_path,
            cache_root,
            walk_identity.as_deref(),
        ) {
            Ok(signal) => signal,
            Err(_) => {
                return preparation_cache_sweep_report(
                    removed,
                    bytes,
                    filesystem_entries_reclaimed,
                    false,
                );
            }
        };
        match signal {
            Some(crate::preparation::rotation_journal::JournalProbe::Unknown) => {
                return preparation_cache_sweep_report(
                    removed,
                    bytes,
                    filesystem_entries_reclaimed,
                    false,
                );
            }
            Some(crate::preparation::rotation_journal::JournalProbe::Pending) => {
                if !inventory.complete {
                    // Individual SQLite rows are exact, independently validated
                    // recovery records. Process them for fairness, but preserve
                    // the incomplete bit so this partial inventory cannot ack.
                    complete = false;
                }
                if let Some(mut root_identity) = walk_identity {
                    let generation = match crate::preparation::rotation_journal::begin_lap(
                        resource_db_path,
                        cache_root,
                        &root_identity,
                    ) {
                        Ok(generation) => generation,
                        Err(_) => {
                            complete = false;
                            u64::MAX
                        }
                    };
                    if generation != u64::MAX {
                        rotation_journal_lap_active = true;
                        rotation_journal_lap = Some(PreparationRotationJournalLap {
                            resource_db_path: resource_db_path.to_path_buf(),
                            cache_root: cache_root.to_path_buf(),
                            root_identity: root_identity.clone(),
                            live_identity: current_identity
                                .clone()
                                .filter(|live| *live != root_identity),
                            generation,
                            finished: false,
                        });
                        if !inventory.complete {
                            crate::warn_unrecorded(
                                "retain incomplete preparation rotation journal lap",
                                crate::preparation::rotation_journal::mark_lap_incomplete(
                                    resource_db_path,
                                    cache_root,
                                    &root_identity,
                                ),
                            );
                        }
                        'journal_pages: loop {
                            if check_preparation_sweep_deadline(deadline).is_err() {
                                complete = false;
                                break;
                            }
                            let page = match crate::preparation::rotation_journal::next_page(
                                resource_db_path,
                                cache_root,
                                &root_identity,
                            ) {
                                Ok(page) => page,
                                Err(_) => {
                                    // Recovery of the last debt saved under an
                                    // old identity moves the root row on to the
                                    // live one, keeping its lap. Continue that
                                    // same lap there, so this pass can settle
                                    // it instead of leaving it incomplete for
                                    // later passes to resume.
                                    if let Some(live) = rotation_journal_lap
                                        .as_ref()
                                        .and_then(|lap| lap.live_identity.clone())
                                        && crate::preparation::rotation_debt::journal_root_identity_for_walk(
                                            resource_db_path,
                                            cache_root,
                                            Some(&live),
                                        )
                                        .as_deref()
                                            == Some(live.as_slice())
                                        && let Some(lap) = rotation_journal_lap.as_mut()
                                    {
                                        lap.root_identity = live.clone();
                                        lap.live_identity = None;
                                        root_identity = live;
                                        continue;
                                    }
                                    complete = false;
                                    break;
                                }
                            };
                            if page.entries.is_empty() {
                                if !page.lap_exhausted {
                                    complete = false;
                                }
                                break;
                            }
                            for entry in page.entries {
                                if check_preparation_sweep_deadline(deadline).is_err() {
                                    complete = false;
                                    break 'journal_pages;
                                }
                                let Some(repository) = entry.repository else {
                                    complete = false;
                                    continue;
                                };
                                if !entry.payload_valid {
                                    complete = false;
                                    continue;
                                }
                                let payload = match crate::preparation::rotation_journal::load(
                                    resource_db_path,
                                    cache_root,
                                    &root_identity,
                                    &repository,
                                ) {
                                    Ok(Some(payload)) => payload,
                                    _ => {
                                        complete = false;
                                        continue;
                                    }
                                };
                                if crate::preparation::rotation_debt::check_journal_payload_for_walk(
                                    cache_root,
                                    &repository,
                                    &payload,
                                    &root_identity,
                                )
                                .is_err()
                                {
                                    complete = false;
                                    continue;
                                }
                                let grant = match acquire_preparation_cache_lease(
                                    &mut coordinator,
                                    resource_db_path,
                                    cache_root,
                                    &repository,
                                    deadline,
                                ) {
                                    Ok(grant) => grant,
                                    Err(PreparationCacheLeaseError::Busy)
                                    | Err(PreparationCacheLeaseError::Unavailable(_)) => {
                                        complete = false;
                                        continue;
                                    }
                                    Err(PreparationCacheLeaseError::Deadline) => {
                                        complete = false;
                                        break 'journal_pages;
                                    }
                                };
                                let recovery =
                                    crate::preparation::recover_rotation_debt_for_cache_sweep_with_binding(
                                        cache_root,
                                        expected_root_identity,
                                        resource_db_path,
                                        &repository,
                                        root_binding,
                                        deadline,
                                    );
                                let released =
                                    release_preparation_cache_lease(&mut coordinator, &grant);
                                if !released {
                                    complete = false;
                                }
                                if !account_journal_rotation_recovery(
                                    recovery,
                                    &mut removed,
                                    &mut bytes,
                                    &mut filesystem_entries_reclaimed,
                                ) {
                                    complete = false;
                                }
                            }
                        }
                    }
                } else {
                    complete = false;
                }
            }
            Some(crate::preparation::rotation_journal::JournalProbe::NoDebt) | None => {}
        }
    }

    if let Some(reason) = coverage_deferral {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let observed_empty = preparation_cache_is_observed_empty(
            cache_root,
            expected_root_identity,
            root_binding,
            deadline,
        );
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let observed_empty = false;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(lap) = rotation_journal_lap.as_mut() {
            // Recovery settlement is independent of the consumer census.
            // Nonempty unwitnessed cache content remains deferred.
            lap.finish(complete);
        }
        return PreparationCacheSweepReport {
            entries_removed: removed,
            bytes_reclaimed: bytes,
            filesystem_entries_reclaimed,
            complete: complete && observed_empty,
            coverage_deferral: (!observed_empty).then_some(reason),
        };
    }

    let live_roots = match discover_live_roots(deadline) {
        Ok(roots) => roots,
        Err(_) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
    };
    if live_roots.is_empty() {
        return preparation_cache_sweep_report(removed, bytes, filesystem_entries_reclaimed, false);
    }
    let live_keys = match current_preparation_keys(&live_roots, deadline) {
        Ok(keys) => keys,
        Err(_) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
    };
    if check_preparation_sweep_deadline(deadline).is_err() {
        return preparation_cache_sweep_report(removed, bytes, filesystem_entries_reclaimed, false);
    }
    let cache_metadata = match std::fs::symlink_metadata(cache_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let root_absent =
                crate::preparation::rotation_debt::cache_root_absent_under_observed_parent(
                    cache_root, deadline,
                )
                .unwrap_or(false);
            let no_inventory_debt =
                inventory.repositories.is_empty() && inventory.blocked_repositories.is_empty();
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                complete && no_inventory_debt && root_absent && !rotation_journal_lap_active,
            );
        }
        Err(_) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
    };
    if cache_metadata.file_type().is_symlink() || !cache_metadata.is_dir() {
        return preparation_cache_sweep_report(removed, bytes, filesystem_entries_reclaimed, false);
    }
    if check_preparation_sweep_deadline(deadline).is_err() {
        return preparation_cache_sweep_report(removed, bytes, filesystem_entries_reclaimed, false);
    }
    let repositories = match std::fs::read_dir(cache_root) {
        Ok(entries) => entries,
        Err(_) => {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
    };
    if check_preparation_sweep_deadline(deadline).is_err() {
        return preparation_cache_sweep_report(removed, bytes, filesystem_entries_reclaimed, false);
    }
    for repository in repositories {
        if check_preparation_sweep_deadline(deadline).is_err() {
            complete = false;
            break;
        }
        let Ok(repository) = repository else {
            complete = false;
            break;
        };
        let repository_path = repository.path();
        let Ok(repository_type) = repository.file_type() else {
            complete = false;
            break;
        };
        if repository_type.is_symlink() || !repository_type.is_dir() {
            complete = false;
            continue;
        }
        let Some(repository_name) = repository_path.file_name().and_then(|name| name.to_str())
        else {
            return PreparationCacheSweepReport {
                entries_removed: removed,
                bytes_reclaimed: bytes,
                filesystem_entries_reclaimed,
                complete: false,
                coverage_deferral: None,
            };
        };
        let Some((lease_repository, retired)) =
            preparation_cache_repository_identity(repository_name)
        else {
            complete = false;
            continue;
        };
        if root_binding.is_some_and(|binding| binding.validate().is_err()) {
            return preparation_cache_sweep_report(
                removed,
                bytes,
                filesystem_entries_reclaimed,
                false,
            );
        }
        if retired {
            if inventory.block_legacy_retired || blocked_repositories.contains(lease_repository) {
                complete = false;
                continue;
            }
            let grant = match acquire_preparation_cache_lease(
                &mut coordinator,
                resource_db_path,
                cache_root,
                lease_repository,
                deadline,
            ) {
                Ok(grant) => grant,
                Err(PreparationCacheLeaseError::Busy) => {
                    complete = false;
                    continue;
                }
                Err(PreparationCacheLeaseError::Deadline) => {
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
                Err(PreparationCacheLeaseError::Unavailable(_reason)) => {
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
            };
            if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                complete = false;
                if !release_preparation_cache_lease(&mut coordinator, &grant) {
                    complete = false;
                }
                continue;
            }
            // Inventory ran before this lease was acquired. A writer may
            // have published durable rotation debt in that gap, then crashed
            // and released the lease. Reclassify under the lease before the
            // generic retired-tree path can gain deletion authority.
            if !account_rotation_recovery(
                crate::preparation::recover_rotation_debt_for_cache_sweep_with_binding(
                    cache_root,
                    expected_root_identity,
                    resource_db_path,
                    lease_repository,
                    root_binding,
                    deadline,
                ),
                &mut removed,
                &mut bytes,
                &mut filesystem_entries_reclaimed,
                &mut complete,
            ) {
                if !release_preparation_cache_lease(&mut coordinator, &grant) {
                    complete = false;
                }
                continue;
            }
            // The budget rotator renames a complete repository store while
            // holding the original repository lease. The retired path is no
            // longer used by writers, but the same lease prevents cleanup
            // from racing another rotation or active preparation command.
            let outcome = (|| {
                if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                let current_roots = match discover_live_roots(deadline) {
                    Ok(roots) => roots,
                    Err(_) => return PreparationCacheSweepOutcome::Stop(0),
                };
                if current_preparation_keys(&current_roots, deadline).is_err() {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if repository_path.parent() != Some(cache_root)
                    || !is_real_directory(cache_root)
                    || !retired_preparation_store_layout(&repository_path, Some(deadline))
                {
                    return PreparationCacheSweepOutcome::Protected;
                }
                let usage =
                    match crate::disk_headroom::directory_usage_bounded(&repository_path, deadline)
                    {
                        Some(usage) => usage,
                        None => return PreparationCacheSweepOutcome::Stop(0),
                    };
                if check_preparation_sweep_deadline(deadline).is_err()
                    || repository_path.parent() != Some(cache_root)
                    || !is_real_directory(cache_root)
                    || !retired_preparation_store_layout(&repository_path, Some(deadline))
                {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if !crate::preparation::preparation_cache_root_identity_matches(
                    cache_root,
                    expected_root_identity,
                ) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                match remove_preparation_cache_tree_with_binding_and_observer(
                    &repository_path,
                    Some(deadline),
                    root_binding,
                    before_mutation_observer,
                ) {
                    Ok((TreeRemoval::Complete, count)) => {
                        PreparationCacheSweepOutcome::Removed(usage.bytes, count)
                    }
                    Ok((TreeRemoval::Interrupted, count)) => {
                        PreparationCacheSweepOutcome::Stop(count)
                    }
                    Err(error) => PreparationCacheSweepOutcome::Failed(error.entries_reclaimed),
                }
            })();
            if !release_preparation_cache_lease(&mut coordinator, &grant) {
                complete = false;
            }
            match outcome {
                PreparationCacheSweepOutcome::Removed(reclaimed, count) => {
                    removed += 1;
                    bytes = bytes.saturating_add(reclaimed);
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                }
                PreparationCacheSweepOutcome::Protected => {
                    complete = false;
                    continue;
                }
                PreparationCacheSweepOutcome::Failed(count) => {
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                    complete = false;
                }
                PreparationCacheSweepOutcome::Stop(count) => {
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
            }
            continue;
        }
        if blocked_repositories.contains(lease_repository) {
            complete = false;
            continue;
        }
        let entries = match std::fs::read_dir(&repository_path) {
            Ok(entries) => entries,
            Err(_) => {
                complete = false;
                break;
            }
        };
        for entry in entries {
            if check_preparation_sweep_deadline(deadline).is_err() {
                return PreparationCacheSweepReport {
                    entries_removed: removed,
                    bytes_reclaimed: bytes,
                    filesystem_entries_reclaimed,
                    complete: false,
                    coverage_deferral: None,
                };
            }
            let Ok(entry) = entry else {
                return PreparationCacheSweepReport {
                    entries_removed: removed,
                    bytes_reclaimed: bytes,
                    filesystem_entries_reclaimed,
                    complete: false,
                    coverage_deferral: None,
                };
            };
            let Ok(file_type) = entry.file_type() else {
                return PreparationCacheSweepReport {
                    entries_removed: removed,
                    bytes_reclaimed: bytes,
                    filesystem_entries_reclaimed,
                    complete: false,
                    coverage_deferral: None,
                };
            };
            if file_type.is_symlink() || !file_type.is_dir() {
                complete = false;
                continue;
            }
            let key = entry.file_name().to_string_lossy().into_owned();
            // The repository-wide package store serves every input set. It
            // is rotated on its own, holding the repository's exclusive lease
            // (so no preparation holds it alone or shared), when no
            // preparation has used it for a week (its cache root was left
            // behind, for example by `[shared_cache] root = "auto"` moving to
            // the checkouts' volume), when its volume is under the free-space
            // reserve, or when a bounded measurement finds it over its cap;
            // the retired tree is then removed at once.
            if is_shared_package_store(&key) {
                let store_path = entry.path();
                let idle = crate::preparation::package_store::store_idle(
                    &store_path,
                    std::time::SystemTime::now(),
                );
                let under_pressure =
                    !idle && crate::preparation::package_store::volume_under_pressure(&store_path);
                // The repository's configured `[shared_cache] max_bytes`, as
                // its last preparation recorded it; 8 GiB when unset or zero.
                let over_cap = !idle
                    && !under_pressure
                    && crate::preparation::package_store::store_exceeds(
                        &store_path,
                        crate::preparation::package_store::store_cap(&store_path),
                        deadline.min(Instant::now() + Duration::from_secs(5)),
                        PACKAGE_STORE_MEASUREMENT_MAX_ENTRIES,
                    ) == Some(true);
                if !(idle || over_cap || under_pressure) {
                    continue;
                }
                let reason = if idle {
                    "unused for a week"
                } else if under_pressure {
                    "volume under the free-space reserve"
                } else {
                    "over its cap"
                };
                let grant = match acquire_preparation_cache_lease(
                    &mut coordinator,
                    resource_db_path,
                    cache_root,
                    lease_repository,
                    deadline,
                ) {
                    Ok(grant) => grant,
                    Err(_) => {
                        crate::phase_telemetry::add("package_store_rotation_busy", Duration::ZERO);
                        complete = false;
                        continue;
                    }
                };
                let retired = if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                    Ok(None)
                } else {
                    crate::preparation::package_store::retire_shared_store(&repository_path)
                };
                if !release_preparation_cache_lease(&mut coordinator, &grant) {
                    complete = false;
                }
                match retired {
                    Ok(Some(retired)) => {
                        crate::phase_telemetry::add(
                            if idle {
                                "package_store_rotated_idle"
                            } else if under_pressure {
                                "package_store_rotated_pressure"
                            } else {
                                "package_store_rotated_over_cap"
                            },
                            Duration::ZERO,
                        );
                        eprintln!(
                            "preparation cache: rotated the shared package store of {lease_repository} ({reason})"
                        );
                        if !remove_retired_package_store(
                            &retired,
                            deadline,
                            root_binding,
                            &mut removed,
                            &mut filesystem_entries_reclaimed,
                        ) {
                            complete = false;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => complete = false,
                }
                continue;
            }
            // A retired package store is referenced by nothing.
            if crate::preparation::package_store::is_retired_store_name(&key) {
                if !remove_retired_package_store(
                    &entry.path(),
                    deadline,
                    root_binding,
                    &mut removed,
                    &mut filesystem_entries_reclaimed,
                ) {
                    complete = false;
                }
                continue;
            }
            if !is_preparation_cache_key(&key) {
                complete = false;
                continue;
            }
            if live_keys.contains(&key) {
                continue;
            }

            let candidate_path = entry.path();
            let grant = match acquire_preparation_cache_lease(
                &mut coordinator,
                resource_db_path,
                cache_root,
                lease_repository,
                deadline,
            ) {
                Ok(grant) => grant,
                Err(PreparationCacheLeaseError::Busy) => {
                    complete = false;
                    continue;
                }
                Err(PreparationCacheLeaseError::Deadline) => {
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
                Err(PreparationCacheLeaseError::Unavailable(_reason)) => {
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
            };
            if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                complete = false;
                if !release_preparation_cache_lease(&mut coordinator, &grant) {
                    complete = false;
                }
                continue;
            }

            // Revalidate durable rotation intent after acquiring the writer's
            // exact lease. A sidecar published after the initial bounded
            // inventory must still take precedence over deleting a child key.
            if !account_rotation_recovery(
                crate::preparation::recover_rotation_debt_for_cache_sweep_with_binding(
                    cache_root,
                    expected_root_identity,
                    resource_db_path,
                    lease_repository,
                    root_binding,
                    deadline,
                ),
                &mut removed,
                &mut bytes,
                &mut filesystem_entries_reclaimed,
                &mut complete,
            ) {
                if !release_preparation_cache_lease(&mut coordinator, &grant) {
                    complete = false;
                }
                continue;
            }

            // The writer and sweeper share this exclusive key. Re-discover
            // liveness only after acquiring it, then hold it through removal
            // so preparation cannot start using the entry between the check
            // and delete.
            let outcome = (|| {
                if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                let current_roots = match discover_live_roots(deadline) {
                    Ok(roots) => roots,
                    Err(_) => return PreparationCacheSweepOutcome::Stop(0),
                };
                let current_keys = match current_preparation_keys(&current_roots, deadline) {
                    Ok(keys) => keys,
                    Err(_) => return PreparationCacheSweepOutcome::Stop(0),
                };
                if current_keys.contains(&key) {
                    return PreparationCacheSweepOutcome::Protected;
                }
                if candidate_path.parent() != Some(repository_path.as_path())
                    || repository_path.parent() != Some(cache_root)
                    || !is_real_directory(cache_root)
                    || !is_real_directory(&repository_path)
                {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if check_preparation_sweep_deadline(deadline).is_err()
                    || !is_real_directory(&candidate_path)
                {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                let usage = match crate::disk_headroom::directory_usage_bounded(
                    &candidate_path,
                    deadline,
                ) {
                    Some(usage) => usage,
                    None => return PreparationCacheSweepOutcome::Stop(0),
                };
                if check_preparation_sweep_deadline(deadline).is_err()
                    || !is_real_directory(cache_root)
                    || !is_real_directory(&repository_path)
                    || !is_real_directory(&candidate_path)
                {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if !crate::preparation::preparation_cache_root_identity_matches(
                    cache_root,
                    expected_root_identity,
                ) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                if root_binding.is_some_and(|binding| binding.validate().is_err()) {
                    return PreparationCacheSweepOutcome::Stop(0);
                }
                match remove_preparation_cache_tree_with_binding_and_observer(
                    &candidate_path,
                    Some(deadline),
                    root_binding,
                    before_mutation_observer,
                ) {
                    Ok((TreeRemoval::Complete, count)) => {
                        PreparationCacheSweepOutcome::Removed(usage.bytes, count)
                    }
                    // Count only a fully removed cache entry. The interrupted
                    // entry can already have lost files, so `bytes` remains a
                    // conservative lower bound for this pass.
                    Ok((TreeRemoval::Interrupted, count)) => {
                        PreparationCacheSweepOutcome::Stop(count)
                    }
                    Err(error) => PreparationCacheSweepOutcome::Failed(error.entries_reclaimed),
                }
            })();
            if !release_preparation_cache_lease(&mut coordinator, &grant) {
                complete = false;
            }
            match outcome {
                PreparationCacheSweepOutcome::Removed(reclaimed, count) => {
                    removed += 1;
                    bytes = bytes.saturating_add(reclaimed);
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                }
                PreparationCacheSweepOutcome::Protected => {
                    complete = false;
                    continue;
                }
                PreparationCacheSweepOutcome::Failed(count) => {
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                    complete = false;
                }
                PreparationCacheSweepOutcome::Stop(count) => {
                    filesystem_entries_reclaimed =
                        filesystem_entries_reclaimed.saturating_add(count);
                    return PreparationCacheSweepReport {
                        entries_removed: removed,
                        bytes_reclaimed: bytes,
                        filesystem_entries_reclaimed,
                        complete: false,
                        coverage_deferral: None,
                    };
                }
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(lap) = rotation_journal_lap.as_mut()
        && !lap.finish(complete)
    {
        complete = false;
    }
    PreparationCacheSweepReport {
        entries_removed: removed,
        bytes_reclaimed: bytes,
        filesystem_entries_reclaimed,
        complete,
        coverage_deferral: None,
    }
}
