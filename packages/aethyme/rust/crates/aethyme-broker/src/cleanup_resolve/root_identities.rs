//! Which commits an archive must be able to recover.

use super::*;

pub(super) fn recovery_bundle_required(plan: &CleanupResolvePlan) -> bool {
    !recovery_bundle_roots(plan).is_empty()
}

pub(super) fn recovery_root_identities_for_plan_parts(
    head: &str,
    branch_ref: &str,
    branch_tip: Option<&str>,
    checkout_branch_ref: Option<&str>,
    checkout_branch_tip: Option<&str>,
) -> Result<Vec<(String, String)>, String> {
    let mut roots = std::collections::BTreeMap::from([("HEAD".to_owned(), head.to_owned())]);
    if let Some(tip) = branch_tip {
        match roots.insert(branch_ref.to_owned(), tip.to_owned()) {
            Some(previous) if previous != tip => {
                return Err("one branch ref resolved to two different archive roots".into());
            }
            _ => {}
        }
    }
    if let (Some(reference), Some(tip)) = (checkout_branch_ref, checkout_branch_tip) {
        match roots.insert(reference.to_owned(), tip.to_owned()) {
            Some(previous) if previous != tip => {
                return Err("one branch ref resolved to two different archive roots".into());
            }
            _ => {}
        }
    }
    Ok(roots.into_iter().collect())
}

/// Prefer an exact captured commit before walking unrelated delivery histories.
/// This only orders witnesses: callers still ask Git to validate ancestry, even
/// for identical strings, so malformed or missing objects remain refusals.
pub(crate) fn delivery_targets_prefer_exact<'a>(
    object_id: &'a str,
    delivery_targets: &'a [String],
) -> impl Iterator<Item = &'a String> {
    delivery_targets
        .iter()
        .filter(move |target| target.as_str() == object_id)
        .chain(
            delivery_targets
                .iter()
                .filter(move |target| target.as_str() != object_id),
        )
}

/// An exact bundled root needs no additional current-delivery ancestry proof.
/// The caller still verifies the archive payload and advertised bundle roots.
pub(super) fn recovery_root_is_available(
    reference: &str,
    object_id: &str,
    bundled_roots: &std::collections::BTreeSet<(String, String)>,
    check_delivery: impl FnOnce() -> Result<bool, String>,
) -> Result<bool, String> {
    if bundled_roots.contains(&(reference.to_owned(), object_id.to_owned())) {
        Ok(true)
    } else {
        check_delivery()
    }
}
