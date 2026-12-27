//! Storage status as JSON.

use super::*;

/// The status document, from the ledger and summary only.
pub fn status_value(host_state: &Path) -> Value {
    let started = std::time::Instant::now();
    let ledger = Ledger::load(host_state);
    let summary = Summary::load(host_state);
    let (budgets, budget_error) = Budgets::load(host_state);
    let class_bytes = ledger.class_bytes();
    // The gate cache's budget is per repository: its class budget is the sum
    // of the budgets of the repositories it holds, each shown with its bytes.
    let gate_repositories = super::super::evict::gate_cache_by_repository(&ledger);
    let gate_budget: u64 = gate_repositories
        .keys()
        .map(|repository| budgets.gate_budget(repository))
        .fold(0, u64::saturating_add);
    let mut classes: BTreeMap<Class, Value> = BTreeMap::new();
    for class in class_bytes.keys() {
        let items: Vec<&super::super::Item> = ledger
            .items
            .iter()
            .filter(|item| item.class == *class)
            .collect();
        let oldest = items
            .iter()
            .map(|item| item.oldest_ms)
            .filter(|ms| *ms > 0)
            .min();
        let reclaimable: u64 = summary
            .reclaimable
            .iter()
            .filter(|entry| entry.class == *class)
            .map(|entry| entry.bytes)
            .sum();
        let why_not = match policy(*class) {
            super::super::Policy::ReportOnly(why) => Some(why),
            _ => None,
        };
        let telemetry = ledger.telemetry.get(class).cloned().unwrap_or_default();
        let budget_bytes = match class {
            Class::GateCache if !gate_repositories.is_empty() => Some(gate_budget),
            _ => budgets.class_bytes(*class),
        };
        classes.insert(
            *class,
            json!({
                "bytes": class_bytes.get(class),
                "entries": items.iter().map(|item| item.entries).sum::<u64>(),
                "oldest_ms": oldest,
                "oldest_age_ms": oldest.map(|ms| super::super::now_ms().saturating_sub(ms)),
                "budget_bytes": budget_bytes,
                "reclaimable_bytes": reclaimable,
                "why_not": why_not,
                "unmeasured": items.iter().filter(|item| item.measured_at_ms == 0).count(),
                "evictions": telemetry.evictions,
                "bytes_reclaimed": telemetry.bytes_reclaimed,
                "over_budget_since_ms": telemetry.over_budget_since_ms,
                "over_budget_ms_total": telemetry.over_budget_ms_total,
            }),
        );
    }
    // Entries beside the archives that are not archives: counted into the
    // class bytes (the disk holds them), named apart, never evicted.
    if let Some(archives) = classes.get_mut(&Class::RecoveryArchives)
        && let Some(object) = archives.as_object_mut()
    {
        object.insert(
            "foreign_bytes".into(),
            json!(
                ledger
                    .items
                    .iter()
                    .filter(|item| item.class == Class::RecoveryArchives)
                    .map(|item| item.foreign_bytes)
                    .sum::<u64>()
            ),
        );
    }
    if let Some(gate) = classes.get_mut(&Class::GateCache)
        && let Some(object) = gate.as_object_mut()
    {
        object.insert(
            "repositories".into(),
            gate_repositories
                .iter()
                .map(|(repository, bytes)| {
                    (
                        repository.clone(),
                        json!({"bytes": bytes, "budget_bytes": budgets.gate_budget(repository)}),
                    )
                })
                .collect::<serde_json::Map<String, Value>>()
                .into(),
        );
        object.insert(
            "last_prune".into(),
            json!(
                ledger
                    .last_pass
                    .as_ref()
                    .and_then(|pass| pass.gate_cache_prune.clone())
            ),
        );
    }
    let unclassified: Vec<Value> = ledger
        .items
        .iter()
        .filter(|item| item.class == Class::Unclassified)
        .map(|item| {
            json!({"root": root_kind_name(item.root_kind), "name": item.name, "bytes": item.bytes})
        })
        .collect();
    let roots: Vec<Value> = ledger
        .roots
        .iter()
        .map(|root| {
            let volume = super::super::device_of(&root.path)
                .and_then(|device| ledger.volumes.iter().find(|volume| volume.device == device));
            json!({
                "kind": root_kind_name(root.kind),
                "path": root.path,
                "bytes": ledger.root_bytes().get(&root.kind),
                "budget_bytes": budgets.root_total(root.kind),
                "free_bytes": volume.map(|volume| volume.free_bytes),
                "floor_bytes": budgets.free_floor_bytes,
                "floor_breaches": volume.map(|volume| volume.floor_breaches),
            })
        })
        .collect();
    // Checkout folders are counted, never walked: the class carries counts
    // per repository and the bytes the deleter measured removing stripped
    // regenerable directories.
    let checkouts = super::super::checkout_counts(host_state);
    let scratch = super::super::session_scratch_usage(host_state);
    let archive_usage = super::super::recovery_archive_usage(host_state);
    let staging = super::super::unfinished_archive_staging(host_state);
    let mut classes = serde_json::to_value(&classes).unwrap_or_else(|_| json!({}));
    // Recovery archives by location: the pool's volume (new archives) and
    // host state (older ones), as the retirement lane last measured them.
    if !archive_usage.is_empty()
        && let Some(object) = classes.as_object_mut()
    {
        let sum = |pick: fn(
            &super::super::RecoveryArchiveUsage,
        ) -> &super::super::ArchiveLocationUsage| {
            json!({
                "archives": archive_usage.values().map(|usage| pick(usage).archives).sum::<usize>(),
                "bytes": archive_usage.values().map(|usage| pick(usage).bytes).sum::<u64>(),
            })
        };
        object.insert(
            "recovery_archives_by_location".into(),
            json!({
                "pool": sum(|usage| &usage.pool),
                "host_state": sum(|usage| &usage.host_state),
                "storage": sum(|usage| &usage.storage),
                "over_bound": archive_usage.values().filter(|usage| usage.over_bound).count(),
                "unique_kept_over_bound": archive_usage.values().map(|usage| usage.unique_kept_over_bound).sum::<usize>(),
                "evicted_total": archive_usage.values().map(|usage| usage.evicted_total).sum::<usize>(),
                "evicted_bytes_total": archive_usage.values().map(|usage| usage.evicted_bytes_total).sum::<u64>(),
                "partial": archive_usage.values().any(|usage| usage.partial),
                "repositories": archive_usage,
                "unfinished_staging": {
                    "directories": staging.len(),
                    "bytes": staging.values().flatten().sum::<u64>(),
                    "unmeasured": staging.values().filter(|bytes| bytes.is_none()).count(),
                },
                "why_not": "measured by checkout retirement; over [cleanup] recovery_archive_bound_gib only fully landed archives are removed",
            }),
        );
    }
    // Session scratch directories live in the worktree pools and go with
    // their session (checkout retirement); the class reports what the
    // retirement lane measured.
    if !scratch.is_empty()
        && let Some(object) = classes.as_object_mut()
    {
        object.insert(
            "session_scratch".into(),
            json!({
                "directories": scratch.values().map(|usage| usage.directories).sum::<usize>(),
                "bytes": scratch.values().map(|usage| usage.bytes).sum::<u64>(),
                "kept": scratch.values().map(|usage| usage.kept).sum::<usize>(),
                "refused": scratch.values().map(|usage| usage.refused).sum::<usize>(),
                "partial": scratch.values().any(|usage| usage.partial),
                "bytes_freed_total": scratch.values().map(|usage| usage.bytes_freed_total).sum::<u64>(),
                "repositories": scratch,
                "why_not": "removed with their session by checkout retirement, not by the storage worker",
            }),
        );
    }
    if !checkouts.is_empty()
        && let Some(object) = classes.as_object_mut()
    {
        object.insert(
            "checkouts".into(),
            json!({
                "folders": checkouts.values().map(|counts| counts.folders).sum::<usize>(),
                "closed_folders": checkouts.values().map(|counts| counts.closed_folders).sum::<usize>(),
                "closed_with_regenerable": checkouts.values().map(|counts| counts.closed_with_regenerable).sum::<usize>(),
                "bytes_freed_by_strip": checkouts.values().map(|counts| counts.bytes_freed_by_strip).sum::<u64>(),
                "sessions_created_today": checkouts.values().map(|counts| counts.sessions_created_today).sum::<usize>(),
                "checkouts_retired_today": checkouts.values().map(|counts| counts.checkouts_retired_today).sum::<usize>(),
                "open_checkouts": checkouts.values().map(|counts| counts.open_checkouts).sum::<usize>(),
                "sampled_checkouts": checkouts.values().map(|counts| counts.sampled_checkouts).sum::<usize>(),
                "estimated_checkout_bytes": checkouts
                    .values()
                    .filter_map(|counts| counts.estimated_checkout_bytes)
                    .reduce(u64::saturating_add),
                "repositories": checkouts,
                "why_not": "folder counts; bytes are an estimate of the open checkouts' regenerable directories, sampled by the idle strip (checkout folders are never walked in one go)",
            }),
        );
    }
    json!({
        "schema": "aethyme.storage-status/v1",
        "updated_at_ms": ledger.updated_at_ms,
        "classes": classes,
        "roots": roots,
        "over_budget": summary.over_budget,
        "unclassified": unclassified,
        "unlanded_archives": summary.unlanded_archives,
        "archive_expiry": {
            "telemetry": ledger.archive_telemetry,
            "expiring_within_7_days": summary.archives_expiring_total,
            "paused_total": ledger.archive_telemetry.paused,
            "notices_reset_total": ledger.archive_telemetry.notices_reset,
            "last_pass_paused": ledger.last_pass.as_ref().and_then(|pass| pass.age_expiry_paused.clone()),
            "last_pass_notices_reset": ledger.last_pass.as_ref().map_or(0, |pass| pass.notices_reset),
        },
        // Host temp folders: not Aethyme's roots; read by the worker, never
        // deleted (`storage.host-temp-large`).
        "host_temp": super::super::host_temp::Reading::load(host_state),
        "artifact_max_age": artifact_max_age_status(&ledger, &budgets, super::super::now_ms()),
        "budgets": budgets,
        "budget_error": budget_error,
        // `storage.toml` `[placement]`: where archives and gate caches go.
        "placement": super::super::placement::status(host_state),
        "last_pass": ledger.last_pass,
        "phases_ms": {"read": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)},
    })
}

/// Compliance with the artifact max age, per class it applies to: the age
/// of the least recently used artifact still there (`oldest_age_ms`) against
/// the max age (`within`: `null` when unknown or the max age is off).
/// Gate cache entries and the Node.js compile cache come from the ledger;
/// gate cache units and the classes outside the ledger from the last pass.
pub fn artifact_max_age_status(ledger: &Ledger, budgets: &Budgets, now: u64) -> Value {
    let max_age_ms = budgets
        .artifact_max_age()
        .map(super::super::evict::duration_ms);
    let within = |age: Option<u64>| -> Value {
        match (age, max_age_ms) {
            (Some(age), Some(max)) => json!(age <= max),
            _ => Value::Null,
        }
    };
    let oldest_child = |class: Class, name: Option<&str>| -> Option<u64> {
        ledger
            .items
            .iter()
            .filter(|item| item.class == class && item.measured)
            .filter(|item| name.is_none_or(|name| item.name == name))
            .flat_map(|item| item.children.iter())
            .map(|child| child.newest_ms.max(child.ctime_ms))
            .filter(|ms| *ms > 0)
            .min()
            .map(|ms| now.saturating_sub(ms))
    };
    let mut classes = serde_json::Map::new();
    let gate = oldest_child(Class::GateCache, None);
    classes.insert(
        "gate_cache".into(),
        json!({"oldest_age_ms": gate, "within": within(gate)}),
    );
    let node = oldest_child(
        Class::ToolCaches,
        Some(crate::node_compile_cache::CACHE_DIRECTORY),
    );
    classes.insert(
        "node_compile_cache".into(),
        json!({
            "oldest_age_ms": node,
            // Today's directory is kept whatever its age; past days go an
            // hour after their last change.
            "rule": "past UTC days go an hour after their last change; today's stays",
        }),
    );
    let last = ledger.last_pass.as_ref();
    if let Some(prune) = last.and_then(|pass| pass.gate_cache_prune.as_ref()) {
        classes.insert(
            "gate_cache_units".into(),
            json!({
                "pruned_for_pile_up": prune.units,
                "pruned_bytes": prune.bytes,
                "kept_in_use": prune.in_use,
                "kept_not_local": prune.not_local,
                "stop": prune.stop,
            }),
        );
    }
    let age = last.and_then(|pass| pass.artifact_age.as_ref());
    if let Some(age) = age {
        for (class, outcome) in &age.classes {
            let mut value = json!(outcome);
            if let Some(object) = value.as_object_mut() {
                object.insert("within".into(), within(outcome.oldest_kept_age_ms));
            }
            classes.insert(class.clone(), value);
        }
    }
    json!({
        "max_age_hours": budgets.artifact_max_age_hours,
        "max_age_ms": max_age_ms,
        "classes": classes,
        "stop": age.map(|age| age.stop.clone()),
    })
}
