//! Estimating loose objects.

use super::*;

/// Estimate the loose objects under `common_dir` from one fan-out directory,
/// as `git gc --auto` does: object names are uniformly distributed, so the
/// entries of `objects/17` times 256 is the whole store within a few percent
/// at the sizes that matter, for one directory read instead of 256.
pub(crate) fn estimated_loose_objects(common_dir: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(common_dir.join("objects").join("17")).ok()?;
    let sampled = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.len() >= 38 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .count() as u64;
    Some(sampled.saturating_mul(256))
}
