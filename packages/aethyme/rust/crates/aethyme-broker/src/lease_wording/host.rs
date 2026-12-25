//! Messages about host resources.

use super::*;

/// A host resource (a build or cache slot) that is busy right now.
pub(crate) fn host_resource_busy(what: &str, retry_after_secs: Option<u64>) -> String {
    let retry = retry_after_secs
        .map(|secs| format!("retry after {secs} s"))
        .unwrap_or_else(|| "retry shortly".into());
    format!(
        "build/cache slot busy (host resource, not a path lease): {what}; waiting is normal; {retry}"
    )
}

/// A host resource request that could not be granted, named by what was
/// requested: a build/cache slot (capacity pools and exclusive cache keys), a
/// port, managed storage, or else a host resource. Only ordinary contention
/// (`resource_contention`) on slots is worth waiting for; port exhaustion, a
/// capacity-policy mismatch, an orphaned holder or a managed-storage refusal
/// says what happened without that advice.
pub(crate) fn host_resource_conflict<'a>(
    code: &str,
    message: &str,
    kinds: impl IntoIterator<Item = &'a str>,
) -> String {
    let kinds: Vec<&str> = kinds.into_iter().collect();
    let slot = |kind: &&str| matches!(*kind, "capacity" | "exclusive_key");
    let noun = if code.starts_with("managed_storage") {
        "managed storage"
    } else if !kinds.is_empty() && kinds.iter().all(slot) {
        "build/cache slot"
    } else if !kinds.is_empty() && kinds.iter().all(|kind| *kind == "tcp_port") {
        "port"
    } else {
        "host resource"
    };
    if code == "resource_contention" && !kinds.is_empty() && kinds.iter().all(slot) {
        host_resource_busy(message, None)
    } else if noun == "host resource" {
        format!("host resource unavailable (not a path lease): {message}")
    } else {
        format!("{noun} unavailable (host resource, not a path lease): {message}")
    }
}
