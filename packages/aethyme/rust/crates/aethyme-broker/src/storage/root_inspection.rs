//! Inspecting one storage root.

use super::*;

pub(super) fn inspect_root(
    raw_path: &Path,
    evaluated_at: i64,
    orphan_worktree_roots_days: u32,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
    verified_worktree_cache_paths: &BTreeSet<PathBuf>,
) -> StorageRoot {
    let filesystem_kind = filesystem_kind(raw_path);
    let path = if filesystem_kind == StorageFilesystemKind::Directory {
        normalise(raw_path)
    } else {
        absolute_path(Path::new("/"), raw_path)
    };
    if filesystem_kind != StorageFilesystemKind::Directory {
        let estimated_bytes = observed_size(raw_path, scan, records);
        let estimated_inodes = observed_inodes(raw_path, records);
        return StorageRoot {
            path,
            filesystem_kind,
            repository_key: None,
            repository_root: None,
            marker_status: StorageMarkerStatus::NotApplicable,
            marker_error: Some("host storage roots must be real directories".into()),
            marker_sha256: None,
            owner_exists: None,
            age_days: None,
            worktree_count: 0,
            on_disk_directory_count: 0,
            git_registered_count: 0,
            ledger_claimed_count: 0,
            retired_count: 0,
            empty: false,
            sized: estimated_bytes.is_some() && estimated_inodes.is_some(),
            estimated_bytes,
            estimated_inodes,
            reconciliation: empty_reconciliation(),
            session_branch_inventory_complete: false,
            session_branches: Vec::new(),
            blockers: vec!["entry is not a real directory and is never swept".into()],
        };
    }

    // A checkout placed directly in the container (`git worktree add` aimed
    // one level too high) is a worktree, not a root. Reconciling it as a root
    // would list its source directories as strays -- removable once anything
    // wrote a marker beside them -- so its children are never enumerated.
    if has_git_marker(&path) {
        let estimated_bytes = observed_size(&path, scan, records);
        let estimated_inodes = observed_inodes(&path, records);
        return StorageRoot {
            age_days: age_days(&path, evaluated_at),
            blockers: vec![foreign_worktree_blocker(&path)],
            empty: false,
            estimated_bytes,
            estimated_inodes,
            filesystem_kind,
            git_registered_count: 0,
            ledger_claimed_count: 0,
            marker_error: None,
            marker_sha256: None,
            marker_status: StorageMarkerStatus::NotApplicable,
            on_disk_directory_count: 0,
            owner_exists: None,
            path,
            reconciliation: empty_reconciliation(),
            repository_key: None,
            repository_root: None,
            retired_count: 0,
            sized: estimated_bytes.is_some() && estimated_inodes.is_some(),
            worktree_count: 0,
            session_branch_inventory_complete: false,
            session_branches: Vec::new(),
        };
    }

    let marker = read_marker(&path);
    let mut blockers = Vec::new();
    if let Some(error) = &marker.error {
        blockers.push(error.clone());
    }
    let (repository_key, repository_root, owner_exists) = marker
        .marker
        .as_ref()
        .map(|marker| {
            (
                Some(marker.repository_key.clone()),
                Some(marker.repository_root.clone()),
                Some(is_real_directory(&marker.repository_root)),
            )
        })
        .unwrap_or((None, None, None));
    let marker_sha256 = (marker.status == StorageMarkerStatus::Valid).then(|| {
        format!(
            "{:x}",
            Sha256::digest(marker.bytes.as_deref().unwrap_or_default())
        )
    });

    let mut disk = BTreeMap::new();
    let mut bookkeeping_only = true;
    match std::fs::read_dir(&path) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        blockers.push(format!("cannot enumerate root entry: {error}"));
                        continue;
                    }
                };
                let child = entry.path();
                if is_infrastructure(entry.file_name().as_ref()) {
                    if entry.file_name()
                        == crate::broker::lifecycle::WORKTREE_VOLUME_PREPARATION_CACHE_ROOT
                    {
                        bookkeeping_only = false;
                        if !verified_worktree_cache_paths.contains(&child) {
                            blockers.push(format!(
                                "{} is a reserved worktree-volume preparation-cache root without a valid repository-bound marker; it is retained",
                                child.display()
                            ));
                        }
                        continue;
                    }
                    // Dotted entries, the session scratch container among
                    // them whatever it holds, are never stray-directory
                    // candidates: the container's directories go with their
                    // sessions through the retirement lane. A container
                    // holding anything else only makes the root non-empty.
                    bookkeeping_only &= is_broker_bookkeeping(&child);
                    continue;
                }
                bookkeeping_only = false;
                if !is_real_directory(&child) {
                    blockers.push(format!(
                        "{} is not a real directory and is never swept",
                        child.display()
                    ));
                    continue;
                }
                // A retired checkout's tombstone is broker-owned content
                // that keeps the root (its note points at saved work), but
                // neither a worktree nor a stray directory to sweep: the
                // retirement lane expires it.
                if crate::broker::is_checkout_tombstone(&child) {
                    crate::phase_telemetry::add(
                        "storage_root_tombstone_retained",
                        std::time::Duration::ZERO,
                    );
                    continue;
                }
                let child = normalise(&child);
                let estimated_bytes = observed_size(&child, scan, records);
                let estimated_inodes = observed_inodes(&child, records);
                disk.insert(
                    child.clone(),
                    DiskObservation {
                        git_marker: has_git_marker(&child),
                        estimated_bytes,
                        estimated_inodes,
                    },
                );
            }
        }
        Err(error) => {
            bookkeeping_only = false;
            blockers.push(format!("cannot enumerate root: {error}"));
        }
    }

    let mut owner_sources = None;
    if let (Some(owner), Some(true)) = (repository_root.as_deref(), owner_exists) {
        match inspect_owner(owner, &path) {
            Ok(sources) => {
                // Binding protects the root's bookkeeping only when the
                // directory would otherwise be proposed as an EmptyRoot.
                // Stray-child cleanup remains independently reviewable.
                if bookkeeping_only
                    && disk.is_empty()
                    && let Some(reason) = sources.empty_root_retention_reason(&path)
                {
                    blockers.push(format!(
                        "durable worktree-root binding: {reason}; keep the root"
                    ));
                }
                owner_sources = Some(sources);
            }
            Err(error) => blockers.push(error),
        }
    }
    if owner_sources
        .as_ref()
        .is_some_and(|sources| !sources.session_branch_inventory_complete)
    {
        blockers.push(
            "local branch refs could not be completely enumerated; branch ownership is unknown and no ref is eligible for removal".into(),
        );
    }

    let mut entries = BTreeMap::new();
    for (path, observation) in &disk {
        entries.insert(
            path.clone(),
            EntryBuilder {
                on_disk: true,
                git_registered: false,
                ledger_claimed: false,
                git_marker: observation.git_marker,
                session_ids: Vec::new(),
                estimated_bytes: observation.estimated_bytes,
                estimated_inodes: observation.estimated_inodes,
            },
        );
    }
    if let Some(sources) = &owner_sources {
        for path in &sources.git_registered {
            entries.entry(path.clone()).or_default().git_registered = true;
        }
        for (path, session_ids) in &sources.ledger_claimed {
            let entry = entries.entry(path.clone()).or_default();
            entry.ledger_claimed = true;
            entry.session_ids = session_ids.clone();
        }
    }
    // A finished session's row outlives its worktree by design. Reporting it
    // as "missing from disk and Git" made every fully cleaned repository look
    // broken, and buried real drift under the record of normal cleanup.
    let mut retired_count = 0;
    if let Some(sources) = &owner_sources {
        entries.retain(|path, entry| {
            let retired = !entry.on_disk && !entry.git_registered && sources.retired.contains(path);
            retired_count += usize::from(retired);
            !retired
        });
    }
    let entries = entries
        .into_iter()
        .map(|(path, entry)| entry.finish(path))
        .collect::<Vec<_>>();
    let reconciliation = StorageReconciliation {
        schema_version: STORAGE_RECONCILIATION_SCHEMA_VERSION,
        on_disk_count: disk.len(),
        git_registered_count: owner_sources
            .as_ref()
            .map_or(0, |sources| sources.git_registered.len()),
        ledger_claimed_count: owner_sources.as_ref().map_or(0, |sources| {
            sources.ledger_claimed.len().saturating_sub(retired_count)
        }),
        retired_count,
        entries,
    };
    let estimated_bytes = observed_size(&path, scan, records);
    let estimated_inodes = observed_inodes(&path, records);
    let sized = estimated_bytes.is_some()
        && estimated_inodes.is_some()
        && reconciliation
            .entries
            .iter()
            .filter(|entry| entry.on_disk)
            .all(|entry| entry.estimated_bytes.is_some() && entry.estimated_inodes.is_some());
    let age_days = age_days(&path, evaluated_at);
    if marker.status != StorageMarkerStatus::Valid {
        blockers.push(format!(
            "root has no usable {WORKTREE_ROOT_MARKER} ownership evidence and is never swept"
        ));
    } else if owner_exists == Some(true) && owner_sources.is_none() {
        blockers.push("owning repository exists but its Git or session ledger could not be inspected; no stray directory is swept".into());
    } else if owner_exists == Some(false) && age_days.is_none() {
        blockers.push("cannot determine orphan root age; no removal is authorized".into());
    } else if owner_exists == Some(false)
        && age_days.is_none_or(|age| age < orphan_worktree_roots_days)
    {
        blockers.push(format!(
            "orphan root is younger than the {orphan_worktree_roots_days} day grace period"
        ));
    }
    // Recovery archives now live on the pool's volume: an orphaned root
    // holding one not proven landed is kept, and the plan says why.
    if owner_exists == Some(false)
        && let Some(reason) = crate::gc::orphan_root_archive_refusal(&path)
    {
        crate::phase_telemetry::add(
            "storage_orphan_root_kept_recovery_archives",
            std::time::Duration::ZERO,
        );
        blockers.push(reason);
    }
    StorageRoot {
        path,
        filesystem_kind,
        repository_key,
        repository_root,
        marker_status: marker.status,
        marker_error: marker.error,
        marker_sha256,
        owner_exists,
        age_days,
        worktree_count: disk.len(),
        on_disk_directory_count: disk.len(),
        git_registered_count: reconciliation.git_registered_count,
        ledger_claimed_count: reconciliation.ledger_claimed_count,
        retired_count: reconciliation.retired_count,
        empty: bookkeeping_only && disk.is_empty(),
        estimated_bytes,
        estimated_inodes,
        sized,
        reconciliation,
        session_branch_inventory_complete: owner_sources
            .as_ref()
            .is_some_and(|sources| sources.session_branch_inventory_complete),
        session_branches: owner_sources
            .as_ref()
            .map_or_else(Vec::new, |sources| sources.session_branches.clone()),
        blockers,
    }
}
