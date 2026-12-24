//! Applying a plan.

use super::*;

/// Remove what plan `digest` named and is still eligible.
pub fn apply(
    store: &mut CollaborationStore,
    digest: &str,
    options: &GcOptions,
) -> Result<GcReport, GcError> {
    apply_with(store, digest, options, &GcHooks::default())
}

pub(crate) fn apply_with(
    store: &mut CollaborationStore,
    digest: &str,
    options: &GcOptions,
    hooks: &GcHooks,
) -> Result<GcReport, GcError> {
    let _authority = crate::local_authority::archive_guard(store)?;
    options.validate()?;
    let Some(_exclusive) = try_exclusive(store)? else {
        return Err(GcError::ArchiveInUse);
    };
    let stored: Option<(String, i64)> = store
        .read_connection()
        .query_row(
            "SELECT body, created_ms FROM gc_plans WHERE digest = ?1",
            [digest],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((body, created_ms)) = stored else {
        return Err(GcError::UnknownPlan {
            digest: digest.to_string(),
        });
    };
    if options.now() - created_ms > PLAN_TTL_MS {
        return Err(GcError::StalePlan {
            digest: digest.to_string(),
        });
    }
    let planned: StoredPlan = serde_json::from_str(&body).map_err(|_| GcError::UnknownPlan {
        digest: digest.to_string(),
    })?;

    // Hold the build lock of every view the plan touches, so no build can
    // revive or publish into it while its directories move. A view being
    // built keeps everything (the survey sees its lock held).
    let mut view_locks = Vec::new();
    let mut own_view_locks = BTreeSet::new();
    let planned_views: BTreeSet<String> = planned
        .items
        .iter()
        .filter(|(kind, _, _)| kind == "view_generation" || kind == "view_build")
        .filter_map(|(_, relpath, _)| relpath.split('/').nth(1).map(str::to_string))
        .collect();
    for view in planned_views {
        let path = crate::analysis_view::views_root(store)
            .join(&view)
            .join(".build.lock");
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            && file.try_lock().is_ok()
        {
            view_locks.push(file);
            own_view_locks.insert(view);
        }
    }

    // Eligibility now, under the exclusive lock.
    let survey = survey(store, options, None, &own_view_locks)?;
    if !survey.blockers.is_empty() {
        return Err(GcError::Blocked(survey.blockers));
    }
    let mut reclaim = Vec::new();
    let mut skipped = Vec::new();
    for (kind, relpath, bytes) in planned.items {
        match survey.candidates.get(&relpath) {
            Some(item) if kind_name(item.kind) == kind && item.bytes == bytes => {
                // An object that does not hash to its name is not ours to judge.
                if item.kind == ItemKind::Object {
                    let intact =
                        object_digest(&relpath).is_some_and(|digest| intact(store, &digest));
                    if !intact {
                        skipped.push((item.clone(), "corrupt_object"));
                        continue;
                    }
                }
                reclaim.push(item.clone());
            }
            Some(item) => skipped.push((item.clone(), "changed_since_plan")),
            None => skipped.push((
                GcItem {
                    kind: match kind.as_str() {
                        "spool_temporary" => ItemKind::SpoolTemporary,
                        "operation_lock" => ItemKind::OperationLock,
                        "view_generation" => ItemKind::ViewGeneration,
                        "view_build" => ItemKind::ViewBuild,
                        _ => ItemKind::Object,
                    },
                    relpath,
                    bytes,
                    class: RetentionClass::Orphan,
                },
                "no_longer_eligible",
            )),
        }
    }
    let entities: Vec<GcEntity> = planned
        .entities
        .into_iter()
        .map(|(kind, id)| {
            if kind == "snapshot" {
                GcEntity::Snapshot(id)
            } else {
                GcEntity::Contribution(id)
            }
        })
        .filter(|entity| survey.entities.contains(entity))
        .collect();

    // Anything an index entry still names stays, unless that entry is marked
    // reclaimed in this generation. An entry created after the plan (say, a
    // refused capture's snapshot that reused a planned orphan) is not in
    // `entities`, so its objects are kept and it stays whole.
    let unmarked_contributions: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT lineage_record_id FROM retained_contributions
             WHERE lineage_record_id NOT IN (SELECT lineage_record_id FROM reclaimed_contributions)",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut named = Closure::new(store);
    for lineage in unmarked_contributions {
        if !entities.contains(&GcEntity::Contribution(lineage.clone())) {
            named.contribution(&lineage)?;
        }
    }
    // A snapshot a surviving contribution names is not marked either.
    let entities: Vec<GcEntity> = entities
        .into_iter()
        .filter(|entity| !matches!(entity, GcEntity::Snapshot(id) if named.snapshots.contains(id)))
        .collect();
    let unmarked_snapshots: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT snapshot_id FROM retained_snapshots
             WHERE snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots)",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in unmarked_snapshots {
        if !entities.contains(&GcEntity::Snapshot(id.clone())) {
            named.snapshot(&id)?;
        }
    }
    let mut kept_items = Vec::new();
    for item in std::mem::take(&mut reclaim) {
        let digest = object_digest(&item.relpath);
        if digest.is_some_and(|digest| named.objects.contains_key(&digest)) {
            skipped.push((item, "named_by_index"));
        } else {
            kept_items.push(item);
        }
    }
    let reclaim = kept_items;

    // Lock files are unlinked directly, each only while holding its flock and
    // only for an operation no retry can resume (#716's contract).
    let (locks, mut reclaim): (Vec<GcItem>, Vec<GcItem>) = reclaim
        .into_iter()
        .partition(|item| item.kind == ItemKind::OperationLock);
    let mut reclaimed_locks = Vec::new();
    for item in locks {
        match unlink_operation_lock(store, &item)? {
            None => reclaimed_locks.push(item),
            Some(reason) => skipped.push((item, reason)),
        }
    }
    // Bound how long the archive stays held.
    if reclaim.len() > MAX_ITEMS_PER_GENERATION {
        for item in reclaim.split_off(MAX_ITEMS_PER_GENERATION) {
            skipped.push((item, "deferred_to_next_generation"));
        }
    }

    // The decision is durable before any file moves.
    let now = now_ms();
    let schema_version = store.schema_version();
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "INSERT INTO gc_generations (plan_digest, state, started_ms) VALUES (?1, 'trashing', ?2)",
        rusqlite::params![digest, now],
    )?;
    let generation = transaction.last_insert_rowid();
    for item in &reclaim {
        transaction.execute(
            "INSERT INTO gc_trash (generation, relpath, bytes) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                generation,
                item.relpath,
                i64::try_from(item.bytes).unwrap_or(i64::MAX)
            ],
        )?;
    }
    if schema_version >= 26 {
        for item in reclaim.iter().filter(|item| item.kind == ItemKind::Object) {
            let Some(digest) = object_digest(&item.relpath) else {
                continue;
            };
            let indexed: Vec<(String, String)> = transaction
                .prepare(
                    "SELECT r.revision_record_id,r.lineage_record_id
                     FROM contribution_revisions r
                     WHERE r.record_sha256=?1
                       AND NOT EXISTS (
                           SELECT 1 FROM reclaimed_contribution_revisions retired
                           WHERE retired.revision_record_id=r.revision_record_id
                       )
                     ORDER BY r.revision_record_id",
                )?
                .query_map([digest.hex()], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (revision_id, lineage) in indexed {
                transaction.execute(
                    "INSERT OR IGNORE INTO reclaimed_contribution_revisions
                         (revision_record_id,generation,reclaimed_ms)
                     VALUES (?1,?2,?3)",
                    rusqlite::params![revision_id, generation, now],
                )?;
                let retired_alias = transaction.execute(
                    "DELETE FROM contribution_briefs
                     WHERE revision_record_id=?1",
                    [&revision_id],
                )?;
                if retired_alias != 0 {
                    crate::collaboration_context::forget(&transaction, &lineage)?;
                }
            }
        }
    }
    for entity in &entities {
        match entity {
            GcEntity::Snapshot(id) => transaction.execute(
                "INSERT OR IGNORE INTO reclaimed_snapshots (snapshot_id, generation, reclaimed_ms)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![id, generation, now],
            )?,
            GcEntity::Contribution(id) => transaction.execute(
                "INSERT OR IGNORE INTO reclaimed_contributions
                     (lineage_record_id, generation, reclaimed_ms)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![id, generation, now],
            )?,
        };
    }
    transaction.execute("DELETE FROM gc_plans WHERE digest = ?1", [digest])?;
    transaction.commit()?;

    let trash = prepare_trash(store, generation)?;
    let mut touched = BTreeSet::new();
    for (index, item) in reclaim.iter().enumerate() {
        move_to_trash(store, generation, &item.relpath, &mut touched)?;
        hooks.moved(index + 1)?;
    }
    for dir in touched.iter().chain(std::iter::once(&trash)) {
        sync_directory(dir)?;
    }
    finish_generation(store, generation)?;
    drop(view_locks);
    reclaim.extend(reclaimed_locks);
    Ok(GcReport {
        generation: Some(generation),
        reclaimed_bytes: reclaim.iter().map(|item| item.bytes).sum(),
        reclaimed: reclaim,
        entities,
        skipped,
    })
}
