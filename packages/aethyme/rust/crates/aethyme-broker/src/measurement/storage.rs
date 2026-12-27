//! Loading and saving size records.

use super::*;

pub(crate) fn size_records_path(main_root: &Path) -> PathBuf {
    main_root.join(SIZE_RECORDS_RELPATH)
}

/// Read what has been measured so far.
///
/// Records are a cache, not a ledger. A missing, unreadable, or unparseable
/// file means the same thing an empty set does -- nothing has been measured --
/// and treating it as an error would let a corrupt cache break every
/// `broker status` on the machine.
pub(crate) fn load_size_records(main_root: &Path) -> SizeRecords {
    std::fs::read(size_records_path(main_root))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<SizeRecords>(&bytes).ok())
        .filter(|records| records.schema_version == SIZE_RECORD_SCHEMA_VERSION)
        .unwrap_or_default()
}

/// Read the size cache for a bounded health pass. A partial or oversized
/// cache is unknown, not an empty inventory: callers must defer the checks
/// that depend on these records.
pub(crate) fn load_size_records_until(main_root: &Path, deadline: Instant) -> Option<SizeRecords> {
    let path = size_records_path(main_root);
    let bytes = match crate::preparation::read_bounded_regular_file_for_liveness(
        &path,
        HEALTH_SIZE_RECORD_READ_LIMIT_BYTES as u64,
        deadline,
    ) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Some(SizeRecords::default()),
        Err(_) => return None,
    };
    Some(
        serde_json::from_slice::<SizeRecords>(&bytes)
            .ok()
            .filter(|records| records.schema_version == SIZE_RECORD_SCHEMA_VERSION)
            .unwrap_or_default(),
    )
}

/// Write measurements back, replacing the file in one rename.
///
/// A half-written cache would be discarded on the next read anyway, but a
/// torn file also loses every record that *was* good, and each of those cost a
/// full walk to obtain.
pub(crate) fn save_size_records(
    main_root: &Path,
    records: &SizeRecords,
) -> Result<(), BrokerOpError> {
    let path = size_records_path(main_root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| crate::BrokerError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(records)?;
    std::fs::write(&temporary, &bytes).map_err(|source| crate::BrokerError::Io {
        path: temporary.clone(),
        source,
    })?;
    std::fs::rename(&temporary, &path).map_err(|source| crate::BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(())
}
