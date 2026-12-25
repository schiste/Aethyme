//! Durable, bounded intent records for interrupted recovery-archive cleanup.
//!
//! A prepared intent is evidence to resume a cleanup only after callers have
//! revalidated its archive, worktree generation, Git identities, and residual
//! snapshot. This module does not authorize deletion by itself.

use crate::atomic_file::write_synced_if_absent;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

mod field_checks;
mod file_identity_checks;
mod intent_checks;
mod intent_io;
mod intent_location;
mod intent_stat;
mod intent_types;
mod path_checks;
mod pinned_checks;
mod pinned_open;
mod pinned_read;
mod private_file_checks;

use field_checks::absolute_path;
use field_checks::safe_key;
use field_checks::valid_git_oid;
use field_checks::valid_sha256;
#[cfg(unix)]
use file_identity_checks::same_file_snapshot;
#[cfg(not(unix))]
use file_identity_checks::same_file_snapshot;
use intent_io::check_deadline;
#[cfg(test)]
pub(crate) use intent_io::read_bounded;
#[cfg(test)]
pub(crate) use intent_io::write_new;
pub(crate) use intent_location::intent_directory;
pub(crate) use intent_location::intent_path;
pub(crate) use intent_location::read_pending_for_session;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use intent_stat::intent_stat_device;
#[cfg(target_os = "linux")]
use intent_stat::intent_stat_mode;
#[cfg(target_os = "macos")]
use intent_stat::intent_stat_mode;
pub(crate) use intent_types::ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION;
pub(crate) use intent_types::ARCHIVE_CLEANUP_POLICY_VERSION;
pub(crate) use intent_types::ArchiveCleanupIntent;
#[cfg(test)]
pub(crate) use intent_types::ArchiveCleanupResidualEntry;
pub(crate) use intent_types::ArchiveCleanupResidualKind;
use intent_types::INTENT_DIRECTORY_RELATIVE;
pub(crate) use intent_types::IntentWriteError;
use intent_types::MAX_DISPOSABLE_ROOTS;
use intent_types::MAX_IDENTITY_STRING_BYTES;
use intent_types::MAX_INTENT_FILE_BYTES;
use intent_types::MAX_RELATIVE_PATH_BYTES;
use intent_types::MAX_RELATIVE_PATH_COMPONENTS;
use intent_types::MAX_RESIDUAL_ENTRIES;
use intent_types::MAX_RESIDUAL_PATH_BYTES;
use intent_types::MAX_TOTAL_PATH_COMPONENTS;
use path_checks::add_path_components;
use path_checks::contained_relative_path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_checks::named_directory_matches;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_checks::named_intent_matches;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_checks::verify_intent_file_metadata;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_open::open_intent_directory;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_read::IntentDirectoryBinding;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_read::PinnedIntentDirectory;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use pinned_read::read_pending_for_session_unix;
#[cfg(unix)]
use private_file_checks::verify_owned_private;
#[cfg(not(unix))]
use private_file_checks::verify_owned_private;
use private_file_checks::verify_private_parent;

#[cfg(test)]
mod tests {
    use super::{
        ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION, ARCHIVE_CLEANUP_POLICY_VERSION,
        ArchiveCleanupIntent, ArchiveCleanupResidualEntry, ArchiveCleanupResidualKind,
        MAX_RELATIVE_PATH_COMPONENTS, MAX_TOTAL_PATH_COMPONENTS, intent_path, read_bounded,
        write_new,
    };
    use std::time::{Duration, Instant};

    fn private_tempdir() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        crate::host_state::protect_host_state_path(directory.path(), true).unwrap();
        directory
    }

    fn sample_intent() -> ArchiveCleanupIntent {
        ArchiveCleanupIntent {
            schema_version: ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION,
            policy_version: ARCHIVE_CLEANUP_POLICY_VERSION,
            session_id: 42,
            repository_key: "repo-aabbccddeeff0011".into(),
            repository_root: "/repos/main".into(),
            worktree_path: "/worktrees/42".into(),
            branch_ref: "refs/heads/agent/task".into(),
            branch_tip: "a".repeat(40),
            head: "a".repeat(40),
            plan_digest: "b".repeat(64),
            archive_path: "/state/recovery-archives/repo/42-archive".into(),
            archive_manifest_sha256: "c".repeat(64),
            ignored_policy_sha256: "d".repeat(64),
            root_generation_sha256: "e".repeat(64),
            worktree_device: 1,
            worktree_inode: 2,
            git_pointer_device: 1,
            git_pointer_inode: 3,
            git_admin_path: "/repo/.git/worktrees/42".into(),
            git_admin_device: 1,
            git_admin_inode: 4,
            git_common_path: "/repo/.git".into(),
            git_common_device: 1,
            git_common_inode: 5,
            mount_identity_sha256: "f".repeat(64),
            disposable_ignored_directory_roots: vec!["target".into()],
            residual_entries: vec![ArchiveCleanupResidualEntry {
                path: "src/main.rs".into(),
                kind: ArchiveCleanupResidualKind::RegularFile,
                device: 1,
                inode: 7,
                mode: 0o644,
                bytes: 5,
                sha256: Some("0".repeat(64)),
            }],
        }
    }

    #[test]
    fn intent_round_trip_preserves_archive_generation_and_residual_bindings() {
        let directory = private_tempdir();
        let path = intent_path(directory.path(), 42).unwrap();
        let intent = sample_intent();
        write_new(&path, &intent).unwrap();
        let decoded = read_bounded(&path, Instant::now() + Duration::from_secs(2)).unwrap();
        assert_eq!(decoded, intent);
    }

    #[test]
    fn existing_intent_is_never_replaced() {
        let directory = private_tempdir();
        let path = intent_path(directory.path(), 42).unwrap();
        let intent = sample_intent();
        write_new(&path, &intent).unwrap();
        let existing = std::fs::read(&path).unwrap();
        assert_eq!(
            write_new(&path, &intent),
            Err(super::IntentWriteError::Existing)
        );
        assert_eq!(std::fs::read(&path).unwrap(), existing);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_intent_is_rejected_without_following_or_replacing_it() {
        let directory = private_tempdir();
        let target = directory.path().join("operator-choice.json");
        std::fs::write(&target, b"operator data").unwrap();
        let path = intent_path(directory.path(), 42).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(read_bounded(&path, Instant::now() + Duration::from_secs(2)).is_err());
        assert_eq!(
            write_new(&path, &sample_intent()),
            Err(super::IntentWriteError::Existing)
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"operator data");
    }

    #[test]
    fn unsupported_policy_versions_and_unknown_fields_fail_closed() {
        let value = serde_json::to_value(sample_intent()).unwrap();
        let mut unsupported = value.clone();
        unsupported["policy_version"] = serde_json::json!(999);
        assert!(ArchiveCleanupIntent::decode(&serde_json::to_vec(&unsupported).unwrap()).is_err());
        let mut unknown = value;
        unknown["future_authority"] = serde_json::json!(true);
        assert!(ArchiveCleanupIntent::decode(&serde_json::to_vec(&unknown).unwrap()).is_err());
    }

    #[test]
    fn residual_paths_cannot_escape_or_overlap_disposable_directories() {
        let mut intent = sample_intent();
        intent.residual_entries[0].path = "../outside".into();
        assert!(intent.validate().is_err());

        let mut intent = sample_intent();
        intent.residual_entries[0].path = "target/new-file".into();
        assert!(intent.validate().is_err());
    }

    #[test]
    fn disposable_root_prefix_checks_catch_nonadjacent_overlap() {
        let mut intent = sample_intent();
        // `a-x` sorts between `a` and `a/x`, so comparing only adjacent roots
        // misses that the last root is inside the first.
        intent.disposable_ignored_directory_roots = vec!["a".into(), "a-x".into(), "a/x".into()];
        assert!(
            intent
                .validate()
                .unwrap_err()
                .contains("disposable roots overlap")
        );
    }

    #[test]
    fn relative_paths_reject_drive_syntax_colons_and_excessive_depth() {
        let mut intent = sample_intent();
        intent.residual_entries[0].path = "C:/outside".into();
        assert!(intent.validate().is_err());

        let mut intent = sample_intent();
        intent.disposable_ignored_directory_roots = vec!["src/name:stream".into()];
        assert!(intent.validate().is_err());

        let mut intent = sample_intent();
        intent.residual_entries[0].path =
            std::iter::repeat_n("x", MAX_RELATIVE_PATH_COMPONENTS + 1)
                .collect::<Vec<_>>()
                .join("/");
        assert!(
            intent
                .validate()
                .unwrap_err()
                .contains("component-depth bound")
        );
    }

    #[test]
    fn large_disjoint_manifest_and_root_lists_validate_with_bounded_indexes() {
        let mut intent = sample_intent();
        const ITEM_COUNT: usize = 10_000;
        intent.residual_entries = (0..ITEM_COUNT)
            .map(|index| ArchiveCleanupResidualEntry {
                path: format!("files/{index:05}"),
                kind: ArchiveCleanupResidualKind::RegularFile,
                device: 1,
                inode: index as u64 + 2,
                mode: 0o644,
                bytes: 0,
                sha256: Some("0".repeat(64)),
            })
            .collect();
        intent.disposable_ignored_directory_roots = (0..ITEM_COUNT)
            .map(|index| format!("ignored/{index:05}"))
            .collect();
        assert!(intent.validate().is_ok());
    }

    #[test]
    fn total_path_component_bound_is_checked_before_prefix_indexing() {
        let mut intent = sample_intent();
        let suffix = std::iter::repeat_n("x", MAX_RELATIVE_PATH_COMPONENTS - 1)
            .collect::<Vec<_>>()
            .join("/");
        intent.disposable_ignored_directory_roots = (0..=MAX_TOTAL_PATH_COMPONENTS
            / MAX_RELATIVE_PATH_COMPONENTS)
            .map(|index| format!("root-{index:05}/{suffix}"))
            .collect();
        assert!(
            intent
                .validate()
                .unwrap_err()
                .contains("total component bound")
        );
    }

    #[test]
    fn expired_and_oversized_intents_are_rejected_before_decode() {
        let directory = private_tempdir();
        let path = intent_path(directory.path(), 42).unwrap();
        std::fs::write(&path, vec![b'x'; 32 * 1024 * 1024 + 1]).unwrap();
        crate::host_state::protect_host_state_path(&path, false).unwrap();
        assert!(
            read_bounded(&path, Instant::now() + Duration::from_secs(2))
                .unwrap_err()
                .contains("read byte bound")
        );

        let small = directory.path().join("expired.json");
        write_new(&small, &sample_intent()).unwrap();
        assert!(read_bounded(&small, Instant::now() - Duration::from_millis(1)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn group_or_world_readable_intent_is_rejected() {
        use std::os::unix::fs::PermissionsExt;

        let directory = private_tempdir();
        let path = intent_path(directory.path(), 42).unwrap();
        write_new(&path, &sample_intent()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            read_bounded(&path, Instant::now() + Duration::from_secs(2))
                .unwrap_err()
                .contains("privately owned")
        );
    }
}
