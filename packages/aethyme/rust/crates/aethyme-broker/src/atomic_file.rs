//! Small, private atomic-file primitive shared by host-state writers.
//!
//! A named temporary file gives every writer a random, create-only path and
//! owns cleanup through Drop. The caller supplies the final publication
//! operation so it can choose rename, hard-link publication, or another
//! filesystem primitive without duplicating the fragile temporary-file
//! lifecycle.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

mod publish;
mod staged;

pub(crate) use publish::write_synced_if_absent;
pub(crate) use publish::write_synced_if_absent_named;
pub(crate) use staged::with_synced_temporary;
pub(crate) use staged::with_synced_temporary_named;

#[cfg(test)]
mod tests {
    use super::{
        with_synced_temporary, with_synced_temporary_named, write_synced_if_absent,
        write_synced_if_absent_named,
    };

    /// A temporary a killed writer leaves behind must carry the name its
    /// directory's readers recognise.
    #[test]
    fn a_named_temporary_carries_the_prefix_and_suffix() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("plan.json");
        let seen = with_synced_temporary_named(&target, ".writer-tmp-", ".json", b"x", |path| {
            Ok(path.file_name().unwrap().to_string_lossy().into_owned())
        })
        .unwrap();
        assert!(
            seen.starts_with(".writer-tmp-") && seen.ends_with(".json"),
            "{seen}"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);

        assert!(write_synced_if_absent_named(&target, ".writer-tmp-", ".json", b"one").unwrap());
        assert!(!write_synced_if_absent_named(&target, ".writer-tmp-", ".json", b"two").unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"one");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_publication_leaves_no_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("marker.json");
        let error = with_synced_temporary(&target, b"payload", |_| {
            Err::<(), _>(std::io::Error::other("publish failed"))
        })
        .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_existing_old_temporary_name_does_not_block_publication() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("journal.json");
        std::fs::write(directory.path().join(".journal.json-1234"), b"stale").unwrap();

        with_synced_temporary(&target, b"payload", |temporary| {
            std::fs::rename(temporary, &target)
        })
        .unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"payload");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }
    #[test]
    fn no_replace_publication_preserves_an_existing_operator_choice() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("config.toml");
        std::fs::write(&target, b"operator bytes").unwrap();
        assert!(!write_synced_if_absent(&target, b"broker bytes").unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"operator bytes");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn no_replace_publication_writes_complete_bytes_and_cleans_temporary() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("config.toml");
        assert!(write_synced_if_absent(&target, b"broker bytes").unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"broker bytes");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
