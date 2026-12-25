//! The recorded size of recovery archives per repository.

use super::*;

/// Per-repository recovery archive usage the retirement lane writes after
/// each run (`<host state>/storage-ledger-recovery-archives/<sha256 of the
/// repository root>.json`): bytes and counts by location (the pool's volume,
/// where new archives go, and host state, where older ones stay), the
/// repository's bound and what the bound removed. Shown as
/// `recovery_archives_by_location` by `aethyme storage status`.
pub const RECOVERY_ARCHIVE_USAGE_DIRECTORY: &str = "storage-ledger-recovery-archives";

/// Archives in one location.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveLocationUsage {
    pub archives: usize,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// One repository's recovery archives against its bound.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryArchiveUsage {
    /// Archives on the pool's volume (where new ones are written).
    pub pool: ArchiveLocationUsage,
    /// Archives in host state (written before the move; still restorable).
    pub host_state: ArchiveLocationUsage,
    /// Archives on adopted storage roots (`storage.toml` `[placement]`).
    #[serde(default)]
    pub storage: ArchiveLocationUsage,
    /// `[cleanup] recovery_archive_bound_gib` in bytes (`0`: off).
    pub bound_bytes: u64,
    pub over_bound: bool,
    /// Archives holding work that exists nowhere else, kept although the
    /// total is over the bound.
    pub unique_kept_over_bound: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique_kept_sessions: Vec<i64>,
    /// Removed for size by the last pass.
    pub evicted: usize,
    pub evicted_bytes: u64,
    /// Removed for size, all passes.
    #[serde(default)]
    pub evicted_total: usize,
    #[serde(default)]
    pub evicted_bytes_total: u64,
    /// The measurement stopped at its deadline (a lower bound).
    pub partial: bool,
    /// Every archive found is in the total, measured by this pass or counted
    /// with the size an earlier pass measured (so it can be true of a
    /// `partial` pass). A record from before this field reads as not known.
    #[serde(default)]
    pub total_known: bool,
    /// `total_known` is false for one reason alone: a pool seen before is
    /// absent.
    #[serde(default)]
    pub only_pool_absent: bool,
    /// Removals made some and stopped on their budget with archives past
    /// their retention age left to try.
    #[serde(default)]
    pub eviction_unfinished: bool,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RecoveryArchiveUsageRecord {
    pub(super) repository: String,
    pub(super) usage: RecoveryArchiveUsage,
}

/// The recovery archive usage of every repository that recorded it.
pub fn recovery_archive_usage(host_state: &Path) -> BTreeMap<String, RecoveryArchiveUsage> {
    let _span = crate::phase_telemetry::span("storage_ledger_recovery_archive_usage");
    repository_records::<RecoveryArchiveUsageRecord>(
        host_state.join(RECOVERY_ARCHIVE_USAGE_DIRECTORY),
    )
    .into_iter()
    .map(|record| (record.repository, record.usage))
    .collect()
}

/// Record `repository`'s recovery archive usage in its own file, written
/// atomically: only this repository's worker writes it.
pub fn record_recovery_archive_usage(
    host_state: &Path,
    repository: &str,
    usage: RecoveryArchiveUsage,
) -> io::Result<()> {
    use sha2::Digest as _;
    let directory = host_state.join(RECOVERY_ARCHIVE_USAGE_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    let bytes = serde_json::to_vec(&RecoveryArchiveUsageRecord {
        repository: repository.to_string(),
        usage,
    })
    .map_err(io::Error::other)?;
    write_atomically(&directory.join(name), &bytes)
}
