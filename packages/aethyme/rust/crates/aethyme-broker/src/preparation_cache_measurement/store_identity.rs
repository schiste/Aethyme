//! Which cache root and store a measurement describes.

use super::*;

/// The digest naming a cache root, shared with the budget-check stamp key.
pub(crate) fn cache_root_key(cache_root: &Path) -> String {
    let digest = super::super::hash_text(&cache_root.to_string_lossy());
    digest[..12].to_string()
}

/// Digest of a directory's volume-aware identity (device, inode and
/// filesystem identifier); `None` when it is absent or cannot be identified.
pub(crate) fn identity_digest(path: &Path) -> Option<String> {
    let encoded = rotation_debt::DirectoryIdentity::capture(path)
        .and_then(|identity| identity.encode())
        .ok()?;
    let digest = format!("{:x}", Sha256::digest(&encoded));
    Some(digest[..32].to_string())
}

pub(super) fn parse<T: serde::de::DeserializeOwned>(raw: Option<&str>) -> Option<T> {
    raw.and_then(|value| serde_json::from_str::<Option<T>>(value).ok().flatten())
}

/// The inventory a foreground budget check uses in place of its own, when
/// `measurement` still describes the store at `store`. Called with the lease
/// held, after rotation recovery, so a store rotated since the walk has a
/// different identity and the measurement is ignored.
pub(in super::super) fn inventory_for_current_store(
    measurement: &SharedCacheMeasurement,
    store: &Path,
    budget: u64,
) -> Option<SharedCacheInventory> {
    if identity_digest(store) != measurement.store_identity {
        crate::phase_telemetry::add(
            "preparation_cache_measurement_ignored_store_changed",
            Duration::ZERO,
        );
        return None;
    }
    if !measurement.decides(budget) {
        return None;
    }
    Some(
        match (measurement.store_identity.is_some(), measurement.complete) {
            (false, _) => SharedCacheInventory::Absent,
            (true, true) => SharedCacheInventory::Complete {
                bytes: measurement.bytes,
            },
            (true, false) => SharedCacheInventory::OverBudget {
                observed_bytes_lower_bound: measurement.bytes,
            },
        },
    )
}
