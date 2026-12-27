//! Small steps a pass uses.

use super::*;

/// Inputs of one pass, so tests can run it on temporary roots.
pub struct PassInputs<'a> {
    pub host_state: &'a Path,
    pub roots: Vec<Root>,
    pub budgets: Budgets,
    pub free: &'a mut dyn FnMut(&Path) -> Option<(u64, u64)>,
    pub measure_budget: Duration,
    pub pace: Duration,
    /// The lease registry for gate caches.
    pub registry: PathBuf,
    /// Why `storage.toml` could not be read, when the pass runs on default
    /// budgets because of it.
    pub budget_error: Option<String>,
}

/// This pass's landing decisions: the shared prover's counts since `before`.
pub(super) fn landing_delta(
    before: &super::super::landing::LandingStats,
    after: &super::super::landing::LandingStats,
) -> BTreeMap<String, u64> {
    let before = before.as_map();
    after
        .as_map()
        .into_iter()
        .map(|(name, count)| {
            let earlier = before.get(&name).copied().unwrap_or(0);
            (name, count.saturating_sub(earlier))
        })
        .collect()
}

/// Whether `relative` (`<entry>/<child>`) is a day directory of the
/// Node.js compile cache (`node-compile-cache/d<days>`): what
/// `storage_node_compile_cache_day_evicted` counts.
pub(in super::super) fn is_node_compile_cache_day(relative: &str, now: u64) -> bool {
    let mut parts = relative.split('/');
    parts.next() == Some(crate::node_compile_cache::CACHE_DIRECTORY)
        && parts
            .next()
            .and_then(|child| crate::node_compile_cache::past_day(child, now))
            .is_some()
        && parts.next().is_none()
}

/// Drop a removed entry or child from the ledger.
pub(crate) fn forget(ledger: &mut Ledger, candidate: &Candidate) {
    let (name, child) = match candidate.relative.split_once('/') {
        Some((name, child)) => (name, Some(child)),
        None => (candidate.relative.as_str(), None),
    };
    match child {
        None => ledger
            .items
            .retain(|item| !(item.root == candidate.root && item.name == name)),
        Some(child) => {
            for item in &mut ledger.items {
                if item.root == candidate.root && item.name == name {
                    item.children.retain(|entry| entry.name != child);
                    item.bytes = item.bytes.saturating_sub(candidate.bytes);
                }
            }
        }
    }
}
