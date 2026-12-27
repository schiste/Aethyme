//! Choosing where history is cut.

use super::*;

/// Where the cut goes in `ids` (newest first): at least `keep` deep and
/// below every pinned operation. `None` when that would abandon fewer than
/// `keep`.
pub(crate) fn choose_cut(ids: &[&str], keep: u64, pinned: &BTreeSet<String>) -> Option<usize> {
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    let deepest_pin = ids
        .iter()
        .rposition(|id| pinned.contains(*id))
        .map_or(0, |position| position + 1);
    let cut = keep.max(deepest_pin);
    (ids.len().saturating_sub(cut) >= keep.max(1)).then_some(cut)
}

/// Whether `..cutoff` (the cutoff and all its ancestors) spares every
/// pinned operation. Merged histories make list order alone insufficient.
pub(crate) fn cut_spares(
    repo: &Path,
    cutoff: &str,
    pinned: &BTreeSet<String>,
) -> Result<bool, WalkError> {
    let mut doomed = Protected::default();
    doomed.extend(repo, vec![cutoff.to_string()], true)?;
    Ok(!pinned.iter().any(|id| doomed.operations.contains(id)))
}
