//! Bounded descriptor-relative inventory, logging, and removal for environment
//! cache entries. The selected host-state root is canonicalized once; every
//! descendant is then opened without following links or crossing the cache
//! root's mount identity.

#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::managed_storage_inventory as fs;
#[cfg(target_os = "macos")]
use std::ffi::CStr;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::ffi::{CString, OsStr, OsString};
use std::fmt;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::fs::File;
use std::io;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Instant;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod bounded_reads;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod budget;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod build_listing;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod build_removal;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod completion_marker;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod directory_open;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod entry_listing;
mod error;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod handles;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod identity;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod identity_checks;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod inventory;
mod inventory_types;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod log_open;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod log_reading;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod log_write;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod marker_removal;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod mount_checks;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod name_reading;
mod prune_log;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod root_open;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod template_listing;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod tree_measure;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unsupported_reads;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unsupported_removal;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use bounded_reads::read_key;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use bounded_reads::read_regular_file;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use budget::Budget;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use build_listing::list_builds;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use build_removal::remove_build;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg(test)]
use build_removal::remove_build_with_marker_hook;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use completion_marker::{completion_marker, last_used_at_ms};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use directory_open::{open_child_directory, open_relative_directory, optional_directory};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use entry_listing::{is_staging, list_cache_entries, utf8_name};
pub(crate) use error::CacheGcFsError;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use handles::{CacheRoot, CompletionMarker, Entry, OpenedBuildDirectory, TreeMeasure};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use identity::{has_bounded_file_size, identity, io_error};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use identity_checks::{verify_same, verify_same_object};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use inventory::{inventory, inventory_for_prune};
pub(crate) use inventory_types::{
    BuildEntry, CacheFsIdentity, CacheInventory, DeleteOutcome, TemplateEntry,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use log_open::open_log_file;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use log_open::open_prune_log;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use log_reading::{cache_io_error, read_log_tail};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use log_write::{append_prune_log, tail_prune_log};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use marker_removal::invalidate_completion_marker;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use marker_removal::remove_template_marker;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use mount_checks::verify_same_mount;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use name_reading::{c_name, list_entries, read_names};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use prune_log::CACHE_PRUNE_TAIL_WINDOW_BYTES;
pub(crate) use prune_log::CachePruneLog;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use root_open::{open_cache_root, validate_cache_root_path, verify_cache_root_fd};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use template_listing::{count_templates, list_templates, open_template_parent};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use tree_measure::tree_measure;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use unsupported_reads::{
    inventory, inventory_for_prune, open_prune_log, read_regular_file,
};
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) use unsupported_removal::{remove_build, remove_template_marker};

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_ENTRIES: usize = 100_000;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_DEPTH: usize = 64;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_DURATION: Duration = Duration::from_secs(3);

/// The longest a caller that names its own deadline may be given. A caller
/// without a deadline keeps `MAX_DURATION`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_EXPLICIT_DURATION: Duration = Duration::from_secs(15 * 60);

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_KEY_BYTES: usize = 4096;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_TEMPLATE_MARKER_BYTES: usize = 1024 * 1024;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_TEMPLATE_MARKER_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    fn build_tree(root: &Path) -> PathBuf {
        let entry = root.join("cache/builds/repo/component/digest");
        std::fs::create_dir_all(entry.join("output")).unwrap();
        std::fs::write(entry.join(".key"), "cache-lock-key").unwrap();
        std::fs::write(entry.join(".complete"), b"").unwrap();
        std::fs::write(entry.join("output/app.bin"), b"payload").unwrap();
        entry
    }

    #[test]
    fn inventory_refuses_a_symlinked_hierarchy_before_proposing_any_work() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        std::fs::create_dir_all(root.join("cache/builds")).unwrap();
        let outside = temporary.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("sentinel"), b"leave me").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("cache/builds/repo")).unwrap();

        let error = inventory(&root, None).unwrap_err();
        assert_eq!(error.code, "unsafe_path");
        assert_eq!(
            std::fs::read(outside.join("sentinel")).unwrap(),
            b"leave me"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inventory_and_removal_refuse_same_device_bind_mounts() {
        use std::os::unix::fs::MetadataExt as _;

        struct BindMount(CString);
        impl Drop for BindMount {
            fn drop(&mut self) {
                // SAFETY: the CString is a valid NUL-terminated target path
                // for the bind mount created by this test.
                unsafe { libc::umount2(self.0.as_ptr(), 0) };
            }
        }

        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory_before_mount = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory_before_mount.builds.first().unwrap().clone();
        let outside = temporary.path().join("outside");
        let mountpoint = entry_path.join("output/mounted");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir(&mountpoint).unwrap();
        std::fs::write(outside.join("sentinel"), b"leave me").unwrap();
        assert_eq!(
            std::fs::metadata(&outside).unwrap().dev(),
            std::fs::metadata(&mountpoint).unwrap().dev(),
            "the bind mount fixture must share st_dev with the cache"
        );
        let source = CString::new(outside.as_os_str().as_bytes()).unwrap();
        let target = CString::new(mountpoint.as_os_str().as_bytes()).unwrap();
        // SAFETY: source and target are stable NUL-terminated absolute paths;
        // MS_BIND creates the same-filesystem mount boundary under the cache.
        if unsafe {
            libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            )
        } < 0
        {
            let error = std::io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(libc::EPERM) | Some(libc::EACCES)) {
                eprintln!("skipping bind-mount regression without mount permission: {error}");
                return;
            }
            panic!("could not create same-device bind mount fixture: {error}");
        }
        let _mount = BindMount(target);

        let inventory_error = inventory(&root, None).unwrap_err();
        assert_eq!(inventory_error.code, "unsafe_path");

        let removal_error = remove_build(
            &root,
            &inventory_before_mount.cache_root,
            inventory_before_mount.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            None,
        )
        .unwrap_err();
        assert_eq!(removal_error.code, "unsafe_path");
        assert!(!entry_path.join(".complete").exists());
        assert_eq!(
            std::fs::read(outside.join("sentinel")).unwrap(),
            b"leave me"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inventory_refuses_a_bind_mounted_file_inside_a_build() {
        use std::os::unix::fs::MetadataExt as _;

        struct BindMount(CString);
        impl Drop for BindMount {
            fn drop(&mut self) {
                // SAFETY: the CString is a valid NUL-terminated target path
                // for the bind mount created by this test.
                unsafe { libc::umount2(self.0.as_ptr(), 0) };
            }
        }

        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory_before_mount = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory_before_mount.builds.first().unwrap().clone();
        let outside = temporary.path().join("outside.bin");
        let mountpoint = entry_path.join("output/mounted.bin");
        std::fs::write(&outside, b"leave me").unwrap();
        std::fs::write(&mountpoint, b"hidden target").unwrap();
        assert_eq!(
            std::fs::metadata(&outside).unwrap().dev(),
            std::fs::metadata(&mountpoint).unwrap().dev(),
            "the bind mount fixture must share st_dev with the cache"
        );
        let source = CString::new(outside.as_os_str().as_bytes()).unwrap();
        let target = CString::new(mountpoint.as_os_str().as_bytes()).unwrap();
        // SAFETY: source and target are stable NUL-terminated absolute paths;
        // MS_BIND creates the same-filesystem mount boundary under the cache.
        if unsafe {
            libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            )
        } < 0
        {
            let error = std::io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(libc::EPERM) | Some(libc::EACCES)) {
                eprintln!("skipping file bind-mount regression without mount permission: {error}");
                return;
            }
            panic!("could not create same-device file bind mount fixture: {error}");
        }
        let _mount = BindMount(target);

        let inventory_error = inventory(&root, None).unwrap_err();
        assert_eq!(inventory_error.code, "unsafe_path");

        let removal_error = remove_build(
            &root,
            &inventory_before_mount.cache_root,
            inventory_before_mount.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            None,
        )
        .unwrap_err();
        assert_eq!(removal_error.code, "unsafe_path");
        assert!(!entry_path.join(".complete").exists());
        assert_eq!(std::fs::read(&outside).unwrap(), b"leave me");
    }

    #[test]
    fn bounded_metadata_reader_refuses_a_leaf_symlink() {
        let temporary = tempfile::tempdir().unwrap();
        let directory = temporary.path().join("environment");
        std::fs::create_dir_all(&directory).unwrap();
        let outside = temporary.path().join("outside.json");
        std::fs::write(&outside, b"{\"entries\":[]}").unwrap();
        std::os::unix::fs::symlink(&outside, directory.join("cache-uses.json")).unwrap();

        let error = read_regular_file(&directory, "cache-uses.json", 1024, None).unwrap_err();

        assert_eq!(error.code, "unsafe_path");
        assert_eq!(std::fs::read(&outside).unwrap(), b"{\"entries\":[]}");
    }

    #[test]
    fn removal_unlinks_a_leaf_symlink_without_following_its_target() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let outside = temporary.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("sentinel"), b"leave me").unwrap();
        std::os::unix::fs::symlink(outside.join("sentinel"), entry_path.join("output/link"))
            .unwrap();
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory
            .builds
            .iter()
            .find(|entry| entry.repository == "repo")
            .unwrap();
        let mut journal_started = false;

        let removed = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || {
                journal_started = true;
                Ok(())
            },
            None,
        )
        .unwrap();

        assert_eq!(removed, DeleteOutcome::Removed);
        assert!(journal_started);
        assert_eq!(
            std::fs::read(outside.join("sentinel")).unwrap(),
            b"leave me"
        );
        assert!(!entry_path.exists());
    }

    #[test]
    fn removal_refuses_a_replaced_ancestor_without_traversing_its_symlink() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();
        let builds = root.join("cache/builds");
        let repo_path = builds.join("repo");
        let saved_repo = builds.join("repo-saved");
        let outside = temporary.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("sentinel"), b"leave me").unwrap();
        std::fs::rename(&repo_path, &saved_repo).unwrap();
        std::os::unix::fs::symlink(&outside, &repo_path).unwrap();

        let error = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            None,
        )
        .unwrap_err();

        assert_eq!(error.code, "unsafe_path");
        assert_eq!(
            std::fs::read(saved_repo.join("component/digest/output/app.bin")).unwrap(),
            b"payload"
        );
        assert!(
            std::fs::symlink_metadata(&repo_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(outside.join("sentinel")).unwrap(),
            b"leave me"
        );
    }

    #[test]
    fn removal_refuses_a_replaced_candidate_identity() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();
        let replacement = entry_path.with_file_name("replacement");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::write(replacement.join("sentinel"), b"leave me").unwrap();
        std::fs::remove_dir_all(&entry_path).unwrap();
        std::fs::rename(&replacement, &entry_path).unwrap();

        let error = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            None,
        )
        .unwrap_err();

        assert_eq!(error.code, "identity_changed");
        assert_eq!(
            std::fs::read(entry_path.join("sentinel")).unwrap(),
            b"leave me"
        );
    }

    #[test]
    fn removal_resumes_after_the_final_key_was_unlinked() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();
        let last_used = candidate.last_used_at_ms;
        std::fs::remove_file(entry_path.join("output/app.bin")).unwrap();
        std::fs::remove_file(entry_path.join(".key")).unwrap();
        std::fs::remove_file(entry_path.join(".complete")).unwrap();

        let removed = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            last_used,
            true,
            || panic!("a resumed deletion must not rewrite its start receipt"),
            None,
        )
        .unwrap();

        assert_eq!(removed, DeleteOutcome::Removed);
        assert!(!entry_path.exists());
    }

    #[test]
    fn missing_completion_marker_cannot_start_deletion_with_an_unknown_timestamp() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();
        std::fs::remove_file(entry_path.join(".complete")).unwrap();

        let refused = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            None,
            false,
            || panic!("missing completion evidence must not authorize a deletion receipt"),
            None,
        )
        .unwrap_err();

        assert_eq!(refused.code, "used_since_plan");
        assert!(entry_path.join("output/app.bin").exists());
    }

    #[test]
    fn interrupted_payload_removal_keeps_marker_invalidated_and_rejects_recompletion() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();

        let interrupted = remove_build_with_marker_hook(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            || Err("simulated interruption after marker invalidation".into()),
            None,
        )
        .unwrap_err();

        assert_eq!(interrupted.code, "deletion_interrupted");
        assert!(!entry_path.join(".complete").exists());
        assert!(entry_path.join("output/app.bin").exists());

        std::fs::write(entry_path.join(".complete"), b"").unwrap();
        let reused = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            true,
            || panic!("a resumed deletion must not rewrite its start receipt"),
            None,
        )
        .unwrap_err();
        assert_eq!(reused.code, "used_since_plan");
        assert!(entry_path.join("output/app.bin").exists());

        std::fs::remove_file(entry_path.join(".complete")).unwrap();
        let removed = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            true,
            || panic!("a resumed deletion must not rewrite its start receipt"),
            None,
        )
        .unwrap();

        assert_eq!(removed, DeleteOutcome::Removed);
        assert!(!entry_path.exists());
    }

    #[test]
    fn resumed_deletion_refuses_a_replacement_build_identity() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap().clone();

        let interrupted = remove_build_with_marker_hook(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Ok(()),
            || Err("simulated interruption after marker invalidation".into()),
            None,
        )
        .unwrap_err();
        assert_eq!(interrupted.code, "deletion_interrupted");

        let replacement_path = entry_path.with_file_name("replacement");
        std::fs::create_dir_all(replacement_path.join("output")).unwrap();
        std::fs::write(replacement_path.join(".key"), "cache-lock-key").unwrap();
        std::fs::write(replacement_path.join(".complete"), b"").unwrap();
        std::fs::write(replacement_path.join("output/app.bin"), b"replacement").unwrap();
        let old_path = entry_path.with_file_name("original");
        std::fs::rename(&entry_path, &old_path).unwrap();
        std::fs::rename(&replacement_path, &entry_path).unwrap();
        let replacement = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            true,
            || panic!("a resumed deletion must not rewrite its start receipt"),
            None,
        )
        .unwrap_err();

        assert_eq!(replacement.code, "identity_changed");
        assert!(entry_path.join(".complete").exists());
        assert!(entry_path.join("output/app.bin").exists());
    }

    #[test]
    fn a_failed_journal_start_receipt_deletes_nothing() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let entry_path = build_tree(&root);
        let inventory = inventory(&root, None).unwrap().unwrap();
        let candidate = inventory.builds.first().unwrap();
        let error = remove_build(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &candidate.repository,
            &candidate.component,
            &candidate.digest,
            candidate.identity,
            candidate.key.as_deref(),
            candidate.last_used_at_ms,
            false,
            || Err("journal refused".into()),
            None,
        )
        .unwrap_err();

        assert_eq!(error.code, "journal_write_failed");
        assert!(entry_path.join(".key").exists());
        assert!(entry_path.join(".complete").exists());
        assert!(entry_path.join("output/app.bin").exists());
    }

    #[test]
    fn entry_budget_refuses_the_next_path_before_inventory_continues() {
        let mut budget = Budget {
            deadline: Instant::now() + Duration::from_secs(1),
            entries: MAX_ENTRIES,
        };

        assert_eq!(budget.visit().unwrap_err().code, "entry_limit");
    }

    #[test]
    fn an_expired_inventory_deadline_withholds_the_scan() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let _entry = build_tree(&root);
        let error = inventory(&root, Some(Instant::now())).unwrap_err();
        assert_eq!(error.code, "deadline_exceeded");
    }

    #[test]
    fn prune_log_rotates_and_tails_through_the_pinned_cache_root() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        std::fs::create_dir_all(root.join("cache")).unwrap();
        let cache = open_cache_root(&root).unwrap().unwrap();
        let mut log = open_prune_log(&root, &cache.path, cache.identity, 1).unwrap();

        log.append("old line\n").unwrap();
        log.append("new line\n").unwrap();

        assert_eq!(
            std::fs::read_to_string(cache.path.join("prune.log")).unwrap(),
            "new line\n"
        );
        assert_eq!(
            std::fs::read_to_string(cache.path.join("prune.log.1")).unwrap(),
            "old line\n"
        );
        assert_eq!(log.tail(2).unwrap(), ["old line", "new line"]);
    }

    #[test]
    fn prune_log_refuses_a_symlink_without_writing_its_target() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let cache_path = root.join("cache");
        std::fs::create_dir_all(&cache_path).unwrap();
        let outside = temporary.path().join("outside.log");
        std::fs::write(&outside, b"keep me").unwrap();
        std::os::unix::fs::symlink(&outside, cache_path.join("prune.log")).unwrap();
        let cache = open_cache_root(&root).unwrap().unwrap();

        let error = open_prune_log(&root, &cache.path, cache.identity, 1024).unwrap_err();

        assert_eq!(error.code, "unsafe_path");
        assert_eq!(std::fs::read(outside).unwrap(), b"keep me");
    }

    #[test]
    fn template_marker_replacement_during_destroy_is_preserved() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("state");
        let component = root.join("cache/templates/repo/component");
        std::fs::create_dir_all(&component).unwrap();
        let marker_path = component.join("1234567890abcdef.json");
        std::fs::write(&marker_path, b"initial marker").unwrap();
        let inventory = inventory_for_prune(&root, None, true).unwrap().unwrap();
        let marker = inventory.templates.first().unwrap();
        let replacement_path = component.join("replacement.tmp");
        let marker_path_for_hook = marker_path.clone();
        let replacement = b"replacement marker".to_vec();

        let error = remove_template_marker(
            &root,
            &inventory.cache_root,
            inventory.cache_identity,
            &marker.repository,
            &marker.component,
            &marker.marker_name,
            marker.parent_identity,
            marker.identity,
            &marker.bytes,
            move |_directory_fd, _contents| {
                std::fs::write(&replacement_path, &replacement)
                    .map_err(|error| error.to_string())?;
                std::fs::rename(&replacement_path, &marker_path_for_hook)
                    .map_err(|error| error.to_string())
            },
            None,
        )
        .unwrap_err();

        assert_eq!(error.code, "identity_changed");
        assert_eq!(std::fs::read(marker_path).unwrap(), b"replacement marker");
    }
}
