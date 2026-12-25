//! The recorded count of checkouts per repository.

use super::*;

/// Per-repository checkout counts the retirement lane writes after each run,
/// one file per repository (`<host state>/storage-ledger-checkouts/<sha256 of
/// the repository root>.json`, so two repositories never overwrite each
/// other), shown as the `checkouts` class of `aethyme storage status`. Counts
/// only: checkout folders are never walked for bytes; the bytes are those the
/// deleter measured while removing stripped directories.
pub const CHECKOUTS_DIRECTORY: &str = "storage-ledger-checkouts";

/// One repository's checkout counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCounts {
    /// Checkout folders on disk the broker knows of.
    pub folders: usize,
    /// Of those, folders of closed or cleaned sessions no open session uses.
    pub closed_folders: usize,
    /// Of those, folders still holding a top-level catalogued regenerable
    /// directory.
    pub closed_with_regenerable: usize,
    /// Bytes the deleter freed removing stripped directories, all runs.
    pub bytes_freed_by_strip: u64,
    pub last_checkouts_stripped: usize,
    pub last_directories_stripped: usize,
    pub observed_at_ms: i64,
    /// Today (UTC): sessions created and checkouts retired, so throughput
    /// against arrivals is visible.
    #[serde(default)]
    pub sessions_created_today: usize,
    #[serde(default)]
    pub checkouts_retired_today: usize,
    /// The UTC day number those two counts belong to; `None` from a release
    /// that did not record it (then the day of `observed_at_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<i64>,
    /// The repository's worktree root (the directory holding its checkouts).
    #[serde(default)]
    pub worktree_root: String,
    /// Open sessions' checkouts, how many of them the idle strip has
    /// measured, the bytes of regenerable directories (dependency trees)
    /// measured in those, and the estimate for all of them: the measured
    /// bytes plus the mean of the measured checkouts still holding bytes for
    /// each one not measured. Measured in small, paced slices by the idle
    /// strip, never in one walk; checkout files Git tracks are not counted.
    #[serde(default)]
    pub open_checkouts: usize,
    #[serde(default)]
    pub sampled_checkouts: usize,
    #[serde(default)]
    pub measured_checkout_bytes: u64,
    /// `None` while no open checkout has been measured (unmeasured, not zero).
    /// Left out of the JSON when `None`, so older readers (a `u64` with a
    /// default) read it as absent rather than failing on `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_checkout_bytes: Option<u64>,
}

/// One repository's recorded counts, with the repository it names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CheckoutCountsRecord {
    pub(super) repository: String,
    pub(super) counts: CheckoutCounts,
}

/// Read the latest atomic records on every call. Keep the directory order
/// when collecting duplicate repository keys, even when reads finish out of
/// order. Small ledgers avoid the thread startup cost.
pub(super) fn repository_records<T: serde::de::DeserializeOwned + Send>(
    directory: PathBuf,
) -> Vec<T> {
    let Ok(listing) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let entries: Vec<_> = listing
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
        .collect();
    let read = |entry: &fs::DirEntry| {
        let bytes = fs::read(entry.path()).ok()?;
        serde_json::from_slice::<T>(&bytes).ok()
    };
    if entries.len() < 64 {
        entries.iter().filter_map(read).collect()
    } else {
        crate::worktree_report::inspect_in_parallel(&entries, read)
            .into_iter()
            .flatten()
            .collect()
    }
}

/// The checkout counts of every repository that recorded them, by
/// repository.
pub fn checkout_counts(host_state: &Path) -> BTreeMap<String, CheckoutCounts> {
    let _span = crate::phase_telemetry::span("storage_ledger_checkout_counts");
    repository_records::<CheckoutCountsRecord>(host_state.join(CHECKOUTS_DIRECTORY))
        .into_iter()
        .map(|record| {
            let mut counts = record.counts;
            // A repository idle since yesterday still says yesterday's
            // "today": its counts are not part of this day.
            let day = |ms: i64| ms.div_euclid(86_400_000);
            let recorded = counts.today.unwrap_or(day(counts.observed_at_ms));
            if recorded != day(crate::clock::epoch_ms()) {
                counts.sessions_created_today = 0;
                counts.checkouts_retired_today = 0;
            }
            (record.repository, counts)
        })
        .collect()
}

/// Record `repository`'s checkout counts in its own file, written
/// atomically: only this repository's worker writes it.
pub fn record_checkout_counts(
    host_state: &Path,
    repository: &str,
    counts: CheckoutCounts,
) -> io::Result<()> {
    use sha2::Digest as _;
    let directory = host_state.join(CHECKOUTS_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let name = format!("{:x}.json", sha2::Sha256::digest(repository.as_bytes()));
    let bytes = serde_json::to_vec(&CheckoutCountsRecord {
        repository: repository.to_string(),
        counts,
    })
    .map_err(io::Error::other)?;
    write_atomically(&directory.join(name), &bytes)
}
