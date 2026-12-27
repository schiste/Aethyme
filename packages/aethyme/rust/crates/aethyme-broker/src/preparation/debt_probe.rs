//! Probing rotation recovery.

use super::*;

pub(crate) fn probe_rotation_recovery(
    _cache_root: &Path,
    expected_root_identity: Option<&[u8]>,
    _resource_db_path: &Path,
    max_entries: usize,
    _deadline: Instant,
) -> rotation_debt::DebtProbe {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        if Instant::now() >= _deadline {
            return rotation_debt::DebtProbe::Unknown;
        }
        let root_identity = match rotation_debt::DirectoryIdentity::capture(_cache_root) {
            Ok(identity) => match identity.encode() {
                Ok(bytes) => Some(bytes),
                Err(_) => return rotation_debt::DebtProbe::Unknown,
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match rotation_debt::cache_root_absent_under_observed_parent(_cache_root, _deadline)
                {
                    Ok(true) => None,
                    _ => return rotation_debt::DebtProbe::Unknown,
                }
            }
            Err(_) => return rotation_debt::DebtProbe::Unknown,
        };
        if !preparation_cache_root_identity_matches(_cache_root, expected_root_identity) {
            return rotation_debt::DebtProbe::Unknown;
        }
        let cache_probe = rotation_debt::probe(_cache_root, max_entries, _deadline);
        let journal_probe =
            match rotation_journal::probe(_resource_db_path, _cache_root, root_identity.as_deref())
            {
                Ok(Some(rotation_journal::JournalProbe::Pending)) => {
                    rotation_debt::DebtProbe::Pending
                }
                Ok(Some(rotation_journal::JournalProbe::Unknown)) | Err(_) => {
                    rotation_debt::DebtProbe::Unknown
                }
                Ok(Some(rotation_journal::JournalProbe::NoDebt)) | Ok(None) => {
                    rotation_debt::DebtProbe::NoDebt
                }
            };
        match (cache_probe, journal_probe) {
            (rotation_debt::DebtProbe::Unknown, _) | (_, rotation_debt::DebtProbe::Unknown) => {
                rotation_debt::DebtProbe::Unknown
            }
            (rotation_debt::DebtProbe::Pending, _) | (_, rotation_debt::DebtProbe::Pending) => {
                rotation_debt::DebtProbe::Pending
            }
            _ => rotation_debt::DebtProbe::NoDebt,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        rotation_debt::DebtProbe::Unknown
    }
}
