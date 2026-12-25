//! Which archives are proven removable, and in what order.

use super::*;

/// Whether an archive can never be shown landed, whatever Git holds: it
/// carries uncommitted content (or is an older format that does not say)
/// or records no root. Refused without a Git check.
pub(super) fn archive_never_lands(archive: &crate::cleanup_resolve::OwnedRecoveryArchive) -> bool {
    archive.holds_uncommitted || archive.recovery_roots.is_empty()
}

/// The order removals are tried in, from `entries` sorted oldest first as
/// (candidate, deferral): deferral is `None` for an archive with no earlier
/// failed or timed-out proof, else (retry due, when it was deferred). The
/// due deferred archive deferred longest ago goes first, alone, so it gets
/// the whole budget; then every candidate never deferred, oldest first.
/// Other deferred archives are passed over this pass, so one archive that
/// cannot be proven never holds back the ones behind it.
pub(super) fn eviction_order(entries: &[(bool, Option<(bool, i64)>)]) -> Vec<usize> {
    let retry = entries
        .iter()
        .enumerate()
        .filter_map(|(index, (candidate, deferral))| match deferral {
            Some((true, at)) if *candidate => Some((*at, index)),
            _ => None,
        })
        .min()
        .map(|(_, index)| index);
    retry
        .into_iter()
        .chain(
            entries
                .iter()
                .enumerate()
                .filter(|(_, (candidate, deferral))| *candidate && deferral.is_none())
                .map(|(index, _)| index),
        )
        .collect()
}
