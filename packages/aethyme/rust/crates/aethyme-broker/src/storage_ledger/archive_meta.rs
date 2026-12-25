//! An archive's metadata and its keep and dismiss markers.

use super::*;

/// What a recovery archive's manifest says about its age.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArchiveMeta {
    pub created_ms: Option<u64>,
    pub min_retention_ms: Option<u64>,
    pub session_id: Option<i64>,
}

/// Read an archive manifest's creation time, minimum retention and session.
/// Age is only ever taken from here, never from file times.
pub(crate) fn archive_meta(path: &Path) -> ArchiveMeta {
    let manifest = path.join("manifest.json");
    let small = fs::metadata(&manifest).is_ok_and(|metadata| metadata.len() <= 32 * 1024 * 1024);
    let value: Option<serde_json::Value> = small
        .then(|| fs::read(&manifest).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let field = |name: &str| value.as_ref().and_then(|value| value.get(name)).cloned();
    // An implausible creation time is unknown: never expired by age.
    let now = now_ms();
    ArchiveMeta {
        created_ms: field("created_at_ms")
            .and_then(|value| value.as_u64())
            .filter(|created| {
                *created >= EARLIEST_MANIFEST_MS && *created <= now.saturating_add(MANIFEST_SKEW_MS)
            }),
        min_retention_ms: field("minimum_archive_retention_ms").and_then(|value| value.as_u64()),
        session_id: field("session_id").and_then(|value| value.as_i64()),
    }
}

/// Suffix of the keep marker written beside an archive directory (outside
/// it, so the archive's own verified file set never changes).
pub const KEEP_SUFFIX: &str = ".aethyme-keep";

/// Suffix of the marker an owner writes beside an archive holding unlanded
/// work to let it expire by age (`storage keep-archive <id> --dismiss`).
pub const DISMISS_SUFFIX: &str = ".aethyme-dismissed";

/// The dismissal marker of the archive at `path`, beside it.
pub fn dismiss_marker(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(DISMISS_SUFFIX);
    path.with_file_name(name)
}

/// The keep marker of the archive at `path`: `<archive>.aethyme-keep` beside it.
pub fn keep_marker(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push(KEEP_SUFFIX);
    path.with_file_name(name)
}
