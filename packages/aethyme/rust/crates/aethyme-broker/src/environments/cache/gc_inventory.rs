//! The cache inventory offered to garbage collection.

use super::{
    BUILDS, CACHE_DIRECTORY, cache_gc_deadline, entries_in_use_until, planned_build_cache_lock,
    repository_dir,
};
use crate::environments::store::EnvironmentStore;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

/// This repository's part of the cache, and the builds `env cache prune`
/// would evict from it now: unused, least recently used first, while the
/// whole cache is over `budget`. Nothing is proposed when live use cannot
/// be known. `None` when the repository has no entries.
pub fn gc_inventory(
    store: Option<&EnvironmentStore>,
    root: &Path,
    repository: &str,
    budget: u64,
    deadline: Option<Instant>,
) -> (
    Option<crate::GcEnvironmentCacheInventory>,
    Vec<crate::GcEnvironmentCacheCandidate>,
) {
    let deadline = cache_gc_deadline(deadline);
    let fallback_cache_root = root.join(CACHE_DIRECTORY);
    let fallback_repo_root = fallback_cache_root
        .join(BUILDS)
        .join(repository_dir(repository));
    let scanned = match crate::resources::cache_gc_fs::inventory(root, deadline) {
        Ok(Some(scanned)) => scanned,
        Ok(None) => return (None, Vec::new()),
        Err(error) => {
            return (
                Some(incomplete_cache_inventory(
                    &fallback_repo_root,
                    budget,
                    error.code,
                    error.to_string(),
                )),
                Vec::new(),
            );
        }
    };
    let repository_directory = repository_dir(repository);
    let mine: Vec<&crate::resources::cache_gc_fs::BuildEntry> = scanned
        .builds
        .iter()
        .filter(|entry| entry.repository == repository_directory)
        .collect();
    let template_entries = scanned
        .templates_by_repository
        .get(&repository_directory)
        .copied()
        .unwrap_or(0);
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    if mine.is_empty() && template_entries == 0 {
        return (None, Vec::new());
    }
    let in_use = match store.map(|store| entries_in_use_until(store, root, deadline)) {
        Some(Ok(in_use)) => in_use,
        Some(Err(reason)) => {
            let code = if reason.contains("bounded deadline") {
                "deadline_exceeded"
            } else {
                "store_unreadable"
            };
            return (
                Some(incomplete_cache_inventory(
                    &scanned.cache_root.join(BUILDS).join(&repository_directory),
                    budget,
                    code,
                    reason,
                )),
                Vec::new(),
            );
        }
        // No store: no environment has ever run, so none uses anything.
        None => HashSet::new(),
    };
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    let mut everything: Vec<(&crate::resources::cache_gc_fs::BuildEntry, bool)> = scanned
        .builds
        .iter()
        .map(|entry| (entry, in_use.contains(&entry.path)))
        .collect();
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    let mut total = scanned.host_total_bytes;
    let host_total_bytes = total;
    let mut unused: Vec<_> = everything
        .iter()
        .filter_map(|(entry, in_use)| (!*in_use).then_some(*entry))
        .collect();
    unused.sort_by_key(|entry| entry.last_used_at_ms.unwrap_or(0));
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    let mut candidates = Vec::new();
    let mut lock_key_refusal = None;
    for entry in unused {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return (
                Some(incomplete_cache_inventory(
                    &scanned.cache_root.join(BUILDS).join(&repository_directory),
                    budget,
                    "deadline_exceeded",
                    "environment cache inventory exceeded its bounded deadline".into(),
                )),
                Vec::new(),
            );
        }
        if total <= budget {
            break;
        }
        let candidate = crate::GcEnvironmentCacheCandidate {
            path: entry.path.to_string_lossy().into_owned(),
            repository: entry.repository.clone(),
            component: entry.component.clone(),
            digest: entry.digest.clone(),
            cache_root: scanned.cache_root.to_string_lossy().into_owned(),
            cache_root_device: scanned.cache_identity.device,
            cache_root_inode: scanned.cache_identity.inode,
            entry_device: entry.identity.device,
            entry_inode: entry.identity.inode,
            cache_key: entry.key.clone(),
            deletion_started: false,
            estimated_bytes: entry.bytes,
            estimated_inodes: Some(entry.inodes),
            last_used_at_ms: entry.last_used_at_ms,
            reason:
                "unused build, least recently used, while the environment cache is over its budget"
                    .into(),
        };
        match planned_build_cache_lock(&candidate) {
            Ok(_) => {
                total = total.saturating_sub(entry.bytes);
                if entry.repository == repository_directory {
                    candidates.push(candidate);
                }
            }
            Err(reason) if lock_key_refusal.is_none() => lock_key_refusal = Some(reason),
            Err(_) => {}
        }
    }
    let builds: Vec<_> = everything
        .drain(..)
        .filter(|(entry, _)| entry.repository == repository_directory)
        .collect();
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    let build_bytes = builds.iter().map(|(entry, _)| entry.bytes).sum();
    let in_use_entries = builds.iter().filter(|(_, in_use)| *in_use).count();
    let in_use_bytes = builds
        .iter()
        .filter(|(_, in_use)| *in_use)
        .map(|(entry, _)| entry.bytes)
        .sum();
    let reclaimable_bytes = candidates
        .iter()
        .map(|candidate| candidate.estimated_bytes)
        .sum();
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return (
            Some(incomplete_cache_inventory(
                &scanned.cache_root.join(BUILDS).join(&repository_directory),
                budget,
                "deadline_exceeded",
                "environment cache inventory exceeded its bounded deadline".into(),
            )),
            Vec::new(),
        );
    }
    let inventory = crate::GcEnvironmentCacheInventory {
        root: scanned
            .cache_root
            .join(BUILDS)
            .join(&repository_directory)
            .to_string_lossy()
            .into_owned(),
        complete: true,
        refusal_code: None,
        budget_bytes: budget,
        host_total_bytes: Some(host_total_bytes),
        build_entries: Some(builds.len()),
        build_bytes: Some(build_bytes),
        in_use_entries: Some(in_use_entries),
        in_use_bytes: Some(in_use_bytes),
        reclaimable_bytes: Some(reclaimable_bytes),
        template_entries: Some(template_entries),
        refused: lock_key_refusal,
    };
    (Some(inventory), candidates)
}

fn incomplete_cache_inventory(
    root: &Path,
    budget: u64,
    code: &str,
    reason: String,
) -> crate::GcEnvironmentCacheInventory {
    crate::GcEnvironmentCacheInventory {
        root: root.to_string_lossy().into_owned(),
        complete: false,
        refusal_code: Some(code.to_string()),
        budget_bytes: budget,
        host_total_bytes: None,
        build_entries: None,
        build_bytes: None,
        in_use_entries: None,
        in_use_bytes: None,
        reclaimable_bytes: None,
        template_entries: None,
        refused: Some(reason),
    }
}
