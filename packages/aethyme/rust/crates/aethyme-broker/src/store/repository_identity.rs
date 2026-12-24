//! Stable per-repository identity stored in the Git common directory.
//!
//! The marker is read-only during migration and inspection. Only an explicit
//! binding transition may create or settle its no-replace publication prefixes.

use crate::error::BrokerError;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use unix::{
    inspect_marker_inventory, marker_temporary_names, open_verified_directory, read_marker_file,
    sync_directory, unlink_temporary, verify_directory_name,
};

mod binding_scope;
mod marker_checks;
mod uuid_marker;

pub(crate) use binding_scope::RepositoryBindingScope;
use marker_checks::absolute_path;
use marker_checks::refusal;
use marker_checks::require_expected_uuid;
pub(crate) use marker_checks::validate_uuid_v4;
pub(crate) use uuid_marker::ensure_repository_uuid_marker;
pub(crate) use uuid_marker::read_repository_uuid_marker;
use uuid_marker::read_repository_uuid_marker_for_explicit_recovery;

const MARKER_NAME: &str = "aethyme-repository-uuid";

const TEMP_PREFIX: &str = ".aethyme-repository-uuid.";

const TEMP_SUFFIX: &str = ".tmp";

const MARKER_HEADER: &str = "AETHYME-REPO-UUID-V1\n";

const MAX_MARKER_BYTES: usize = 64;

#[cfg(unix)]
mod unix;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_uuid_is_canonical_v4() {
        assert!(validate_uuid_v4("f47ac10b-58cc-4372-a567-0e02b2c3d479").is_ok());
        assert!(validate_uuid_v4("f47ac10b-58cc-3372-a567-0e02b2c3d479").is_err());
        assert!(validate_uuid_v4("f47ac10b-58cc-4372-c567-0e02b2c3d479").is_err());
        assert!(validate_uuid_v4("F47AC10B-58CC-4372-A567-0E02B2C3D479").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn explicit_marker_publication_is_stable_and_read_only_reads_do_not_create_it() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(read_repository_uuid_marker(directory.path()).unwrap(), None);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
        let first = ensure_repository_uuid_marker(directory.path(), None).unwrap();
        assert_eq!(
            read_repository_uuid_marker(directory.path()).unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            ensure_repository_uuid_marker(directory.path(), Some(&first)).unwrap(),
            first
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn explicit_marker_recovers_only_exact_temporary_prefix() {
        use std::io::Write as _;
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

        let directory = tempfile::tempdir().unwrap();
        let uuid = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let name = format!("{TEMP_PREFIX}0123456789abcdef0123456789abcdef{TEMP_SUFFIX}");
        let path = directory.path().join(&name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(format!("{MARKER_HEADER}{uuid}\n").as_bytes())
            .unwrap();
        file.sync_all().unwrap();
        assert!(read_repository_uuid_marker(directory.path()).is_err());
        assert_eq!(
            read_repository_uuid_marker_for_explicit_recovery(directory.path()).unwrap(),
            None
        );
        assert_eq!(
            ensure_repository_uuid_marker(directory.path(), Some(uuid)).unwrap(),
            uuid
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert_eq!(
            std::fs::metadata(directory.path().join(MARKER_NAME))
                .unwrap()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn explicit_recovery_inspects_link_pair_without_settling_it() {
        use std::os::unix::fs::OpenOptionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let uuid = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let target = directory.path().join(MARKER_NAME);
        let temporary = directory.path().join(format!(
            "{TEMP_PREFIX}0123456789abcdef0123456789abcdef{TEMP_SUFFIX}"
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .unwrap();
        file.write_all(format!("{MARKER_HEADER}{uuid}\n").as_bytes())
            .unwrap();
        file.sync_all().unwrap();
        std::fs::hard_link(&temporary, &target).unwrap();

        assert!(read_repository_uuid_marker(directory.path()).is_err());
        assert_eq!(
            read_repository_uuid_marker_for_explicit_recovery(directory.path()).unwrap(),
            None
        );
        assert!(target.exists());
        assert!(temporary.exists());

        assert_eq!(
            ensure_repository_uuid_marker(directory.path(), Some(uuid)).unwrap(),
            uuid
        );
        assert!(target.exists());
        assert!(!temporary.exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn explicit_marker_refuses_conflicting_or_unrecognized_prefixes() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join(MARKER_NAME);
        let valid = format!("{MARKER_HEADER}f47ac10b-58cc-4372-a567-0e02b2c3d479\n");
        std::fs::write(&target, valid).unwrap();
        assert!(read_repository_uuid_marker(directory.path()).is_err());
        assert!(read_repository_uuid_marker_for_explicit_recovery(directory.path()).is_err());
        assert!(ensure_repository_uuid_marker(directory.path(), None).is_err());

        std::fs::remove_file(&target).unwrap();
        std::fs::write(
            directory
                .path()
                .join(format!("{TEMP_PREFIX}not-a-canonical-suffix{TEMP_SUFFIX}")),
            b"unknown",
        )
        .unwrap();
        assert!(read_repository_uuid_marker_for_explicit_recovery(directory.path()).is_err());
        assert!(ensure_repository_uuid_marker(directory.path(), None).is_err());
    }
}
