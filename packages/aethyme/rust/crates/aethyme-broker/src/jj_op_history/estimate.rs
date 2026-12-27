//! Whether abandoning is worthwhile.

use super::*;

/// Count the id-named entries of `op_store/operations`.
pub(super) fn count_operation_files(repo: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(store(repo).join("operations")).ok()?;
    let mut count = 0;
    for entry in entries {
        if entry.ok()?.file_name().to_str().is_some_and(is_id) {
            count += 1;
        }
    }
    Some(count)
}

/// Whether the abandon record is younger than `window` (an unreadable one
/// counts as recent).
pub(super) fn abandoned_recently(marker: &Path, now: SystemTime, window: Duration) -> bool {
    match read_marker(marker) {
        Ok(Some(at)) => now_ms(now).saturating_sub(at) < window.as_millis() as u64,
        Ok(None) => false,
        Err(()) => true,
    }
}

/// The dry-run estimate of the abandon, pins considered: distance from the
/// heads stands in for `jj op log`'s order.
pub(super) fn estimate_abandon(
    repo: &Path,
    reachable: &Protected,
    keep: u64,
    pinned: &BTreeSet<String>,
) -> (u64, &'static str) {
    let mut depth: HashMap<String, usize> = HashMap::new();
    let mut queue: VecDeque<(String, usize)> = reachable
        .heads
        .iter()
        .map(|head| (head.clone(), 0))
        .collect();
    while let Some((id, at)) = queue.pop_front() {
        if is_root(&id) || depth.contains_key(&id) {
            continue;
        }
        depth.insert(id.clone(), at);
        if let Some(operation) = read_operation(repo, &id) {
            queue.extend(operation.parents.into_iter().map(|parent| (parent, at + 1)));
        }
    }
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    let deepest_pin = pinned
        .iter()
        .filter_map(|id| depth.get(id))
        .max()
        .map_or(0, |at| at + 1);
    let cut = keep.max(deepest_pin);
    let abandoned = depth.values().filter(|at| **at >= cut).count();
    if abandoned < keep.max(1) {
        (0, "pinned")
    } else {
        (abandoned as u64, "would_abandon")
    }
}

/// Each reachable operation by [`Operation::twin_key`].
pub(super) fn twins(repo: &Path, reachable: &Protected) -> Twins {
    let mut twins = Twins::new();
    for id in &reachable.operations {
        let Some(key) = read_operation(repo, id).and_then(|operation| operation.twin_key()) else {
            continue;
        };
        twins
            .entry(key)
            .and_modify(|twin| *twin = None)
            .or_insert_with(|| Some(id.clone()));
    }
    twins
}
