//! Deleting the judged tracking refs.

use super::*;

/// Delete `refs` (name below `refs/remotes/<remote>/`, expected object) in
/// one transaction with old-value checks; when the transaction fails (a ref
/// moved since it was read), retry one ref at a time and keep the ones that
/// still refuse. Returns the names removed. Refuses any ref outside the
/// namespace.
pub(super) fn delete_tracking_refs(
    root: &std::path::Path,
    remote: &str,
    refs: &[&TrackingRef],
    deadline: Instant,
) -> (Vec<String>, u64) {
    let prefix = format!("refs/remotes/{remote}/");
    let full = |reference: &TrackingRef| format!("{prefix}{}", reference.name);
    let refs = refs
        .iter()
        .copied()
        .filter(|reference| {
            !reference.symbolic
                && reference.name != "HEAD"
                && !reference.name.is_empty()
                && !reference.name.contains(char::is_whitespace)
        })
        .collect::<Vec<_>>();
    if refs.is_empty() {
        return (Vec::new(), 0);
    }
    let budget = || {
        deadline
            .saturating_duration_since(Instant::now())
            .min(crate::git::git_timeout())
    };
    let mut input = String::from("start\noption no-deref\n");
    for reference in &refs {
        input.push_str(&format!(
            "delete {} {}\n",
            full(reference),
            reference.object_id
        ));
    }
    input.push_str("prepare\ncommit\n");
    if !budget().is_zero()
        && run_git(
            root,
            &["-c", "core.fsync=reference", "update-ref", "--stdin"],
            Some(input.as_bytes()),
            budget(),
        )
        .is_ok()
    {
        return (
            refs.iter()
                .map(|reference| reference.name.clone())
                .collect(),
            0,
        );
    }
    let mut removed = Vec::new();
    let mut failed = 0u64;
    for reference in refs {
        if budget().is_zero() {
            break;
        }
        match run_git(
            root,
            &[
                "update-ref",
                "--no-deref",
                "-d",
                &full(reference),
                &reference.object_id,
            ],
            None,
            budget(),
        ) {
            Ok(_) => removed.push(reference.name.clone()),
            Err(_) => failed += 1,
        }
    }
    (removed, failed)
}
