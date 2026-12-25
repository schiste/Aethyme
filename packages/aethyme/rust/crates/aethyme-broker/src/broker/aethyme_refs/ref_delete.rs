//! Deleting a batch of refs at their listed tips.

use super::*;

/// Delete `refs` (full name, expected object) in one transaction with an
/// old-value check per ref; when it is refused (a ref moved since it was
/// read) retry one at a time and keep the ones that still refuse. Returns the
/// names removed and how many were refused.
pub(super) fn delete_refs(
    root: &Path,
    refs: &[&RefEntry],
    deadline: Instant,
) -> (Vec<String>, u64) {
    let refs = refs
        .iter()
        .copied()
        .filter(|entry| {
            !entry.name.is_empty()
                && !entry.name.contains(char::is_whitespace)
                && entry.oid.len() >= 40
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
    for entry in &refs {
        input.push_str(&format!("delete {} {}\n", entry.name, entry.oid));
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
        return (refs.iter().map(|entry| entry.name.clone()).collect(), 0);
    }
    let mut removed = Vec::new();
    let mut refused = 0u64;
    for entry in refs {
        if budget().is_zero() {
            break;
        }
        match run_git(
            root,
            &["update-ref", "--no-deref", "-d", &entry.name, &entry.oid],
            None,
            budget(),
        ) {
            Ok(_) => removed.push(entry.name.clone()),
            Err(_) => refused += 1,
        }
    }
    (removed, refused)
}
