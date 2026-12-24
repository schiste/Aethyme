//! Surveying what could be collected.

use super::*;

/// Everything a plan is computed from.
pub(super) struct Survey {
    pub(super) blockers: Vec<GcBlocker>,
    pub(super) retained: BTreeMap<RetentionClass, ClassTotal>,
    pub(super) protected_bytes: u64,
    pub(super) unknown: Vec<String>,
    pub(super) candidates: BTreeMap<String, GcItem>,
    pub(super) entities: BTreeSet<GcEntity>,
}

/// `resuming` is a generation the caller is finishing, which is therefore
/// not a blocker.
pub(super) fn survey(
    store: &CollaborationStore,
    options: &GcOptions,
    resuming: Option<i64>,
    own_view_locks: &BTreeSet<String>,
) -> Result<Survey, GcError> {
    let now = options.now();
    let connection = store.read_connection();
    let mut blockers = Vec::new();

    // Captures that are not over.
    let active: Vec<String> = connection
        .prepare(
            "SELECT operation_id FROM capture_operations
             WHERE state IN ('intent', 'copying', 'sealed') ORDER BY operation_id",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for operation in &active {
        let path = crate::collaboration_capture::locks_dir(store).join(format!("{operation}.lock"));
        let live = open_lock_file(&path)
            .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        blockers.push(if live {
            GcBlocker {
                kind: "capture_in_progress",
                detail: format!("capture {operation} is running"),
            }
        } else {
            GcBlocker {
                kind: "unrecovered_capture",
                detail: format!(
                    "capture {operation} stopped without an outcome; run \
                     collaboration_capture::recover first"
                ),
            }
        });
    }
    let stray_intents: Vec<String> = connection
        .prepare(
            "SELECT r.operation_id FROM retention_roots r JOIN capture_operations o
                 USING (operation_id)
             WHERE r.kind = 'capture_intent' AND r.released_ms IS NULL
               AND o.state NOT IN ('intent', 'copying', 'sealed')",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for operation in stray_intents {
        blockers.push(GcBlocker {
            kind: "live_capture_intent",
            detail: format!(
                "capture {operation} has ended but still holds an intent root, which protects \
                 objects nothing indexes"
            ),
        });
    }
    let interrupted: Vec<i64> = connection
        .prepare(
            "SELECT generation FROM gc_generations
             WHERE state != 'done' AND generation IS NOT ?1",
        )?
        .query_map([resuming], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for generation in interrupted {
        blockers.push(GcBlocker {
            kind: "interrupted_gc",
            detail: format!(
                "reclamation generation {generation} was interrupted; run \
                 collaboration_gc::resume first"
            ),
        });
    }

    let mut live = live_closure(store, now)?;
    for problem in std::mem::take(&mut live.problems) {
        blockers.push(GcBlocker {
            kind: "dangling_root",
            detail: problem,
        });
    }

    // Unrooted index entries: young ones keep what they name; old ones are
    // reclaimed as a unit.
    let young = |digests: &[ObjectDigest]| {
        digests.iter().any(|digest| {
            modified_ms(&object_path(store, digest)).is_some_and(|ms| ms > now - options.grace_ms)
        })
    };
    let mut kept = Closure::new(store);
    let mut entities = BTreeSet::new();
    let contributions: Vec<(String, String)> = connection
        .prepare(
            "SELECT lineage_record_id, record_sha256 FROM retained_contributions
             WHERE lineage_record_id NOT IN (SELECT lineage_record_id FROM reclaimed_contributions)",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (lineage, record) in &contributions {
        if live.contributions.contains(lineage) {
            continue;
        }
        let record: Vec<ObjectDigest> = parse_hex_digest(record).into_iter().collect();
        if young(&record) {
            kept.contribution(lineage)?;
        } else {
            entities.insert(GcEntity::Contribution(lineage.clone()));
        }
    }
    kept.expand_identity_proofs()?;
    // A young revision may retain an older ancestor contribution. Preserve
    // its index status as well as its objects until that proof loses roots.
    entities.retain(|entity| match entity {
        GcEntity::Contribution(lineage) => !kept.contributions.contains(lineage),
        GcEntity::Snapshot(_) => true,
    });
    let snapshots: Vec<(String, String)> = connection
        .prepare(
            "SELECT snapshot_id, record_sha256 FROM retained_snapshots
             WHERE snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots)",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, record) in &snapshots {
        if live.snapshots.contains(id) || kept.snapshots.contains(id) {
            continue;
        }
        let mut digests: Vec<ObjectDigest> = parse_hex_digest(record).into_iter().collect();
        if let Ok(snapshot_id) = SourceSnapshotId::parse(id) {
            digests.push(ObjectDigest::of_snapshot(&snapshot_id));
        }
        if young(&digests) {
            kept.snapshot(id)?;
        } else {
            entities.insert(GcEntity::Snapshot(id.clone()));
        }
    }
    // Classes for what old entries and released receipts name.
    let mut known: BTreeMap<ObjectDigest, RetentionClass> = BTreeMap::new();
    {
        let mut old = Closure::new(store);
        for entity in &entities {
            match entity {
                GcEntity::Snapshot(id) => old.snapshot(id)?,
                GcEntity::Contribution(lineage) => old.contribution(lineage)?,
            }
        }
        known.extend(old.objects);
        let receipts: Vec<String> = connection
            .prepare("SELECT receipt_sha256 FROM capture_receipts")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for receipt in receipts {
            if let Some(digest) = parse_hex_digest(&receipt) {
                known.entry(digest).or_insert(RetentionClass::Receipt);
            }
        }
    }

    // Every file in the archive.
    let mut retained: BTreeMap<RetentionClass, ClassTotal> = BTreeMap::new();
    let mut protected_bytes = 0;
    let mut unknown = Vec::new();
    let mut candidates = BTreeMap::new();
    debug_assert_eq!(
        objects_dir(store),
        store.project_dir().join("objects/sha256")
    );
    let fan_outs = real_dir_entries(store, "objects/sha256", &mut unknown)?;
    for fan_out in fan_outs {
        let prefix = fan_out
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let relative = |path: &Path| {
            path.strip_prefix(store.project_dir())
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        };
        // A symlinked or non-directory fan-out is reported by
        // `real_dir_entries` below; only the name is checked here.
        if parse_hex_digest(&format!("{prefix}{}", "0".repeat(62))).is_none() {
            unknown.push(relative(&fan_out));
            continue;
        }
        let files = real_dir_entries(store, &format!("objects/sha256/{prefix}"), &mut unknown)?;
        for file in files {
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let metadata = std::fs::symlink_metadata(&file).map_err(|source| io(&file, source))?;
            let Some(digest) =
                parse_hex_digest(&format!("{prefix}{name}")).filter(|_| metadata.is_file())
            else {
                unknown.push(relative(&file));
                continue;
            };
            let bytes = metadata.len();
            if let Some(class) = live.objects.get(&digest) {
                let total = retained.entry(*class).or_default();
                total.objects += 1;
                total.bytes += bytes;
                continue;
            }
            let recent = modified_ms(&file).is_none_or(|ms| ms > now - options.grace_ms);
            if kept.objects.contains_key(&digest) || recent {
                protected_bytes += bytes;
                continue;
            }
            let relpath = object_relpath(&digest);
            candidates.insert(
                relpath.clone(),
                GcItem {
                    kind: ItemKind::Object,
                    relpath,
                    bytes,
                    class: known
                        .get(&digest)
                        .copied()
                        .unwrap_or(RetentionClass::Orphan),
                },
            );
        }
    }

    // Abandoned archive temporaries and ended operations' lock files.
    debug_assert_eq!(spool_dir(store), store.project_dir().join("spool/archive"));
    for path in real_dir_entries(store, "spool/archive", &mut unknown)? {
        {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            let relpath = format!("spool/archive/{name}");
            let regular = std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file());
            if !name.starts_with(".object-") || !regular {
                unknown.push(relpath);
                continue;
            }
            if modified_ms(&path).is_none_or(|ms| ms > now - options.grace_ms) {
                continue;
            }
            let bytes = std::fs::symlink_metadata(&path).map_or(0, |m| m.len());
            candidates.insert(
                relpath.clone(),
                GcItem {
                    kind: ItemKind::SpoolTemporary,
                    relpath,
                    bytes,
                    class: RetentionClass::Orphan,
                },
            );
        }
    }
    debug_assert_eq!(
        crate::collaboration_capture::locks_dir(store),
        store.project_dir().join("spool/capture")
    );
    for path in real_dir_entries(store, "spool/capture", &mut unknown)? {
        {
            if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
                unknown.push(format!(
                    "spool/capture/{}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
                continue;
            }
            let Some(operation) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".lock"))
            else {
                continue;
            };
            let state: Option<String> = connection
                .query_row(
                    "SELECT state FROM capture_operations WHERE operation_id = ?1",
                    [operation],
                    |row| row.get(0),
                )
                .optional()?;
            let ended = matches!(
                state.as_deref(),
                Some("committed" | "acknowledged" | "refused" | "aborted")
            );
            if !ended || modified_ms(&path).is_none_or(|ms| ms > now - options.grace_ms) {
                continue;
            }
            let relpath = format!("spool/capture/{operation}.lock");
            candidates.insert(
                relpath.clone(),
                GcItem {
                    kind: ItemKind::OperationLock,
                    relpath,
                    bytes: 0,
                    class: RetentionClass::Orphan,
                },
            );
        }
    }

    survey_views(
        store,
        ViewClock {
            now,
            grace_ms: options.grace_ms,
        },
        own_view_locks,
        &mut retained,
        &mut protected_bytes,
        &mut unknown,
        &mut candidates,
    )?;

    if !blockers.is_empty() {
        candidates.clear();
        entities.clear();
    }
    unknown.sort();
    Ok(Survey {
        blockers,
        retained,
        protected_bytes,
        unknown,
        candidates,
        entities,
    })
}
