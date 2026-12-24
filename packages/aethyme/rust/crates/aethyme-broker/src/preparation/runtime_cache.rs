//! The runtime probe cache.

use super::*;

/// How a preparation digest learns each runtime's probe output.
pub(super) enum RuntimeKeys<'a> {
    /// Fresh probes a preparation just ran. An unverified probe is keyed on
    /// its executable plus `nonce`, so no other run computes the same key.
    Probed {
        probes: &'a [package_store::RuntimeIdentity],
        nonce: &'a str,
    },
    /// Status reads and storage sweeps: the output a preparation cached for
    /// exactly this executable and command, or an unverified key no
    /// preparation record can match.
    Cached,
}

/// A per-run nonce for unverified runtime keys.
pub(super) fn unverified_runtime_nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    hash_text(&format!("{}-{nanos}", std::process::id()))
}

/// The checkout's cached probe outputs, read within `deadline`; anything
/// missing or unreadable is an empty cache.
pub(super) fn read_runtime_probe_cache(
    root: &Path,
    deadline: Option<Instant>,
) -> BTreeMap<String, package_store::CachedProbe> {
    let Some(path) = package_store::probe_cache_path(root) else {
        return BTreeMap::new();
    };
    let deadline = deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(5));
    match read_bounded_regular_file_for_liveness(&path, 1024 * 1024, deadline) {
        Ok(Some(bytes)) => package_store::parse_probe_cache(&bytes),
        _ => BTreeMap::new(),
    }
}

/// Record verified probe outputs in the checkout's cache. Returns the names
/// of runtimes whose output changed while their executable did not: an
/// unstable probe.
pub(super) fn update_runtime_probe_cache(
    root: &Path,
    config: &PreparationConfig,
    probes: &[package_store::RuntimeIdentity],
) -> Vec<String> {
    let Some(path) = package_store::probe_cache_path(root) else {
        return Vec::new();
    };
    let mut cache = read_runtime_probe_cache(root, None);
    let mut unstable = Vec::new();
    for (probe, runtime) in probes.iter().zip(&config.runtimes) {
        let (true, Some(sha256)) = (probe.verified(), probe.probe_sha256.clone()) else {
            continue;
        };
        let key = package_store::probe_cache_key(&runtime.name, &runtime.command, probe);
        if cache
            .get(&key)
            .is_some_and(|previous| previous.sha256 != sha256)
        {
            unstable.push(runtime.name.clone());
        }
        cache.insert(
            key,
            package_store::CachedProbe {
                sha256,
                summary: probe.probe_summary.clone(),
                recorded_at_ms: now_ms(),
            },
        );
    }
    crate::warn_unrecorded(
        "record runtime probe outputs",
        package_store::write_probe_cache(&path, &cache),
    );
    unstable
}
