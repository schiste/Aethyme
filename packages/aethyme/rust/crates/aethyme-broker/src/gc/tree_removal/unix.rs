use super::{TreeObjectIdentity, TreeRemoval};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::time::Instant;

mod binding_checks;
mod canonical_path;
mod directory_open;
mod drain_removal;
mod entries;
mod entry_delete;
mod entry_removal;
mod entry_stat;
mod errno;
mod frames;
mod identity;
mod limits;
mod listed_kind;
mod pinned_open;
mod root_checks;
mod walk_removal;
mod witness_read;
mod witness_removal;
mod witness_restore;

use binding_checks::{
    ensure_bindings, ensure_named_directory, ensure_named_entry, ensure_named_regular_file,
};
use canonical_path::canonical_parent_without_arbitrary_symlinks;
use directory_open::{c_name, open_directory_at, open_directory_chain};
use drain_removal::drain_directory;
use entries::DirectoryEntries;
use entry_delete::unlink_at;
use entry_stat::stat_at;
use errno::{current_errno, reset_errno};
use frames::{DirectoryBinding, DirectoryFrame};
use identity::filesystem_identity;
#[cfg(target_os = "linux")]
use identity::mount_identity;
#[cfg(target_os = "macos")]
use identity::mount_identity;
use limits::{MAX_WITNESS_RESTORE_BYTES, TREE_REMOVAL_ATTEMPTS};
#[cfg(test)]
pub(super) use listed_kind::FORCE_LISTED_KIND;
pub(super) use listed_kind::ListedKind;
use listed_kind::{effective_listed_kind, listed_kind};
pub(super) use pinned_open::PinnedTreeRemoval;
use witness_read::{WitnessBackup, read_witness};
use witness_restore::{changed_entry_error, restore_after_failure, restore_witness};

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::time::Instant;

    use tempfile::tempdir;

    use super::super::remove_condemned_tree_with_progress;
    use super::*;
    use crate::gc::{
        PinnedTreeRemoval as PublicPinnedTreeRemoval, remove_condemned_tree,
        remove_condemned_tree_with_progress_and_guard,
    };

    fn remove_with_hook<F>(
        root: &Path,
        witness: Option<&str>,
        deadline: Option<Instant>,
        hook: &mut F,
    ) -> io::Result<TreeRemoval>
    where
        F: FnMut() -> io::Result<()>,
    {
        PinnedTreeRemoval::open(root)?.remove(witness, deadline, hook)
    }

    fn remove_with_hooks<F, G>(
        root: &Path,
        witness: Option<&str>,
        deadline: Option<Instant>,
        before_directory_open: &mut F,
        after_witness_unlink: &mut G,
    ) -> io::Result<TreeRemoval>
    where
        F: FnMut() -> io::Result<()>,
        G: FnMut() -> io::Result<()>,
    {
        PinnedTreeRemoval::open(root)?.remove_with_hooks(
            witness,
            deadline,
            before_directory_open,
            after_witness_unlink,
        )
    }

    /// A tree with files, nested directories and two symlinks pointing
    /// out of it; returns the root and the outside directory.
    fn listed_types_tree(base: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(root.join("dir/nested")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside data").unwrap();
        fs::write(root.join("a.txt"), b"a").unwrap();
        fs::write(root.join("dir/b.txt"), b"b").unwrap();
        fs::write(root.join("dir/nested/c.txt"), b"c").unwrap();
        symlink(&outside, root.join("dir-link")).unwrap();
        symlink(outside.join("keep.txt"), root.join("dir/file-link")).unwrap();
        (root, outside)
    }

    /// Three files, two links, two nested directories and the root.
    const LISTED_TYPES_TREE_ENTRIES: usize = 8;

    /// Listing types remove regular files, directories and symlinks; a
    /// symlink is removed as a link and what it points at survives.
    #[test]
    fn listing_types_remove_files_directories_and_links_without_following() {
        let temp = tempdir().unwrap();
        let (root, outside) = listed_types_tree(temp.path());

        let (outcome, unlinks) = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_trusting_listing_types_with_guard(None, || Ok(()))
            .unwrap();

        assert_eq!(outcome, TreeRemoval::Complete);
        assert_eq!(unlinks, LISTED_TYPES_TREE_ENTRIES);
        assert!(!root.exists());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
    }

    /// A listing without types (`DT_UNKNOWN`) falls back to `fstatat`,
    /// and one that calls a directory a non-directory falls back on the
    /// refused unlink; either way the result is the same and no link is
    /// followed.
    #[test]
    fn an_unknown_or_wrong_listing_type_falls_back_to_a_stat() {
        for forced in [ListedKind::Unknown, ListedKind::NonDirectory] {
            let temp = tempdir().unwrap();
            let (root, outside) = listed_types_tree(temp.path());
            FORCE_LISTED_KIND.with(|cell| cell.set(Some(forced)));
            let removed = PublicPinnedTreeRemoval::open(&root)
                .unwrap()
                .remove_trusting_listing_types_with_guard(None, || Ok(()));
            FORCE_LISTED_KIND.with(|cell| cell.set(None));

            let (outcome, unlinks) = removed.unwrap();
            assert_eq!(outcome, TreeRemoval::Complete, "{forced:?}");
            assert_eq!(unlinks, LISTED_TYPES_TREE_ENTRIES, "{forced:?}");
            assert!(!root.exists(), "{forced:?}");
            assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
        }
    }

    /// The ancestors are still re-checked in the listing-type mode, at
    /// least every `LISTED_TYPE_BINDING_CHECK_EVERY` unlinks: a directory
    /// moved out of the tree mid-removal stops it, and most of what was
    /// moved survives.
    #[test]
    fn a_directory_moved_out_stops_listing_type_removal_within_the_cadence() {
        let every = super::super::LISTED_TYPE_BINDING_CHECK_EVERY as usize;
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let moved = temp.path().join("moved");
        fs::create_dir_all(root.join("dir")).unwrap();
        let files = 2 * every;
        for index in 0..files {
            fs::write(root.join(format!("dir/file-{index}")), b"x").unwrap();
        }
        let mut moved_once = false;
        let result = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_trusting_listing_types_with_guard(None, || {
                if !moved_once {
                    moved_once = true;
                    fs::rename(root.join("dir"), &moved)?;
                }
                Ok(())
            });

        let error = result.expect_err("the moved directory stops removal");
        assert!(
            error.entries_reclaimed < every,
            "{}",
            error.entries_reclaimed
        );
        let left = fs::read_dir(&moved).unwrap().count();
        assert!(left > files - every, "{left} of {files} left");
        assert!(root.exists());
    }

    /// On a slow volume the re-check comes from the clock, long before
    /// 256 unlinks: once `LISTED_TYPE_BINDING_CHECK_INTERVAL` has passed
    /// since a directory moved out, the next unlink re-checks and stops.
    #[test]
    fn a_directory_moved_out_stops_listing_type_removal_within_the_interval() {
        let every = super::super::LISTED_TYPE_BINDING_CHECK_EVERY as usize;
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let moved = temp.path().join("moved");
        fs::create_dir_all(root.join("dir")).unwrap();
        let files = 2 * every;
        for index in 0..files {
            fs::write(root.join(format!("dir/file-{index}")), b"x").unwrap();
        }
        let mut mutations = 0_usize;
        let result = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_trusting_listing_types_with_guard(None, || {
                mutations += 1;
                if mutations == 1 {
                    fs::rename(root.join("dir"), &moved)?;
                } else if mutations == 2 {
                    // The volume is slow: the next unlink comes after the
                    // interval.
                    std::thread::sleep(
                        super::super::LISTED_TYPE_BINDING_CHECK_INTERVAL
                            + std::time::Duration::from_millis(20),
                    );
                }
                Ok(())
            });

        let error = result.expect_err("the moved directory stops removal");
        assert!(
            error.entries_reclaimed <= 1,
            "{} files went after the move",
            error.entries_reclaimed
        );
        assert!(fs::read_dir(&moved).unwrap().count() >= files - 1);
    }

    /// A file replaced by a directory (holding a file and a symlink out
    /// of the tree) between the listing and its unlink: the refused
    /// unlink falls back to a stat, the new directory is removed through
    /// its own pinned descriptor, and nothing outside is touched. A file
    /// replaced by a symlink to an outside directory is removed as a
    /// link.
    #[test]
    fn a_file_swapped_mid_removal_is_handled_without_following_anything() {
        for swap_to_directory in [true, false] {
            let temp = tempdir().unwrap();
            let root = temp.path().join("root");
            let outside = temp.path().join("outside");
            fs::create_dir_all(&root).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("keep.txt"), b"outside data").unwrap();
            fs::write(root.join("swapped"), b"file").unwrap();
            let mut swapped = false;
            let result = PublicPinnedTreeRemoval::open(&root)
                .unwrap()
                .remove_trusting_listing_types_with_guard(None, || {
                    if !swapped {
                        swapped = true;
                        fs::remove_file(root.join("swapped"))?;
                        if swap_to_directory {
                            fs::create_dir(root.join("swapped"))?;
                            fs::write(root.join("swapped/inner"), b"inner")?;
                            symlink(&outside, root.join("swapped/link"))?;
                        } else {
                            symlink(&outside, root.join("swapped"))?;
                        }
                    }
                    Ok(())
                });

            let (outcome, _) = result.unwrap();
            assert_eq!(outcome, TreeRemoval::Complete, "{swap_to_directory}");
            assert!(!root.exists(), "{swap_to_directory}");
            assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        }
    }

    /// A listing that reports a directory for a regular file or a
    /// symlink: opening it as a directory (`O_NOFOLLOW | O_DIRECTORY`)
    /// fails, so removal fails safely and nothing it names is followed
    /// or removed.
    #[test]
    fn a_listing_that_calls_a_file_a_directory_fails_safely() {
        for link in [false, true] {
            let temp = tempdir().unwrap();
            let root = temp.path().join("root");
            let outside = temp.path().join("outside");
            fs::create_dir_all(&root).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("keep.txt"), b"outside data").unwrap();
            let entry = root.join("entry");
            if link {
                symlink(&outside, &entry).unwrap();
            } else {
                fs::write(&entry, b"file").unwrap();
            }
            FORCE_LISTED_KIND.with(|cell| cell.set(Some(ListedKind::Directory)));
            let result = PublicPinnedTreeRemoval::open(&root)
                .unwrap()
                .remove_trusting_listing_types_with_guard(None, || Ok(()));
            FORCE_LISTED_KIND.with(|cell| cell.set(None));

            assert!(result.is_err(), "{link}");
            assert!(
                fs::symlink_metadata(&entry).is_ok(),
                "{link}: the entry is left"
            );
            assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
        }
    }

    #[test]
    fn swapping_a_nested_directory_for_a_symlink_does_not_follow_it() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let child = root.join("child");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();
        fs::write(outside.join("keep.txt"), b"outside data").unwrap();

        let mut swapped = false;
        let mut hook = || {
            if !swapped {
                fs::remove_dir(&child)?;
                symlink(&outside, &child)?;
                swapped = true;
            }
            Ok(())
        };
        let result = remove_with_hook(&root, Some("CACHEDIR.TAG"), None, &mut hook);

        assert!(result.is_err(), "the changed child must stop the removal");
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
        assert_eq!(fs::read(root.join("CACHEDIR.TAG")).unwrap(), b"witness");
        assert!(
            fs::symlink_metadata(&child)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn replacing_the_witness_with_a_symlink_does_not_remove_it_as_evidence() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let child = root.join("child");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();
        fs::write(outside.join("keep.txt"), b"outside data").unwrap();

        let mut swapped = false;
        let mut hook = || {
            if !swapped {
                fs::remove_file(root.join("CACHEDIR.TAG"))?;
                symlink(outside.join("keep.txt"), root.join("CACHEDIR.TAG"))?;
                swapped = true;
            }
            Ok(())
        };
        let result = remove_with_hook(&root, Some("CACHEDIR.TAG"), None, &mut hook);

        assert!(result.is_err(), "the changed witness must stop removal");
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
        assert!(
            fs::symlink_metadata(root.join("CACHEDIR.TAG"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn replacing_the_root_after_pin_does_not_remove_the_replacement() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let moved = temp.path().join("moved-root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();
        fs::write(root.join("payload"), b"original").unwrap();
        let pinned = PublicPinnedTreeRemoval::open(&root).unwrap();
        let identity = pinned.object_identity().unwrap();
        assert_eq!(identity.device, fs::metadata(&root).unwrap().dev());
        assert_eq!(identity.inode, fs::metadata(&root).unwrap().ino());

        fs::rename(&root, &moved).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("user-data"), b"preserve").unwrap();
        assert!(pinned.remove(Some("CACHEDIR.TAG"), None).is_err());

        assert_eq!(fs::read(moved.join("payload")).unwrap(), b"original");
        assert_eq!(fs::read(root.join("user-data")).unwrap(), b"preserve");
    }

    #[test]
    fn repeated_guard_stops_after_the_first_payload_unlink() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let first = root.join("first");
        let second = root.join("second");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();

        let mut guard_calls = 0;
        let mut before_mutation = || {
            guard_calls += 1;
            let remaining = [&first, &second]
                .into_iter()
                .filter(|path| path.exists())
                .count();
            if remaining == 1 {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "captured root changed after the first unlink",
                ))
            } else {
                Ok(())
            }
        };

        let error =
            remove_condemned_tree_with_progress_and_guard(&root, None, None, &mut before_mutation)
                .unwrap_err();

        assert_eq!(error.source.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.entries_reclaimed, 1);
        assert_eq!(
            [&first, &second]
                .into_iter()
                .filter(|path| path.exists())
                .count(),
            1
        );
        assert!(root.is_dir());
    }

    #[test]
    fn changed_guard_prevents_witness_restore_and_final_root_unlink() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let witness = root.join("CACHEDIR.TAG");
        fs::create_dir(&root).unwrap();
        fs::write(&witness, b"captured root marker").unwrap();

        let root_is_valid = std::cell::Cell::new(true);
        let mut before_mutation = || {
            if root_is_valid.get() {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "captured root changed after witness unlink",
                ))
            }
        };
        let mut after_witness_unlink = || {
            root_is_valid.set(false);
            Ok(())
        };
        let pinned = PinnedTreeRemoval::open(&root).unwrap();
        let error = pinned
            .remove_with_hooks_and_progress(
                Some("CACHEDIR.TAG"),
                None,
                &mut || Ok(()),
                &mut after_witness_unlink,
                &mut before_mutation,
                |bytes| {
                    assert_eq!(bytes, b"captured root marker");
                    Ok(())
                },
            )
            .unwrap_err();

        assert_eq!(error.source.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.entries_reclaimed, 1);
        assert!(root.is_dir());
        assert!(
            !witness.exists(),
            "failed validation must not restore witness"
        );
    }

    #[test]
    fn missing_requested_witness_refuses_before_mutating_the_tree() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("payload"), b"preserve without witness proof").unwrap();

        let error = remove_condemned_tree(&root, Some("CACHEDIR.TAG"), None).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            fs::read(root.join("payload")).unwrap(),
            b"preserve without witness proof"
        );
    }

    #[test]
    fn edited_same_inode_witness_refuses_before_mutating_the_tree() {
        use std::io::Write;
        use std::os::unix::fs::MetadataExt;

        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let witness = root.join("CACHEDIR.TAG");
        fs::create_dir(&root).unwrap();
        fs::write(&witness, b"registered owner marker").unwrap();
        fs::write(root.join("payload"), b"preserve after marker edit").unwrap();
        let original_inode = fs::metadata(&witness).unwrap().ino();
        let pinned = PublicPinnedTreeRemoval::open(&root).unwrap();

        let mut edited = File::options()
            .write(true)
            .truncate(true)
            .open(&witness)
            .unwrap();
        edited.write_all(b"forged owner marker!").unwrap();
        edited.sync_all().unwrap();
        assert_eq!(fs::metadata(&witness).unwrap().ino(), original_inode);

        let error = pinned
            .remove_verified_witness("CACHEDIR.TAG", None, |bytes| {
                if bytes == b"registered owner marker" {
                    Ok(())
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "witness differs from the registered owner payload",
                    ))
                }
            })
            .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            fs::read(root.join("payload")).unwrap(),
            b"preserve after marker edit"
        );
        assert_eq!(fs::read(witness).unwrap(), b"forged owner marker!");
    }

    #[test]
    fn verified_witness_removal_reports_interruption_and_resume_progress() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("witness"), b"recorded owner").unwrap();
        fs::write(root.join("payload"), b"remove once").unwrap();

        let (outcome, entries_reclaimed) = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_verified_witness_with_progress("witness", Some(Instant::now()), |bytes| {
                assert_eq!(bytes, b"recorded owner");
                Ok(())
            })
            .unwrap();

        assert_eq!(outcome, TreeRemoval::Interrupted);
        assert_eq!(entries_reclaimed, 1);
        assert!(!root.join("payload").exists());
        assert_eq!(fs::read(root.join("witness")).unwrap(), b"recorded owner");

        let (outcome, entries_reclaimed) = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_verified_witness_with_progress("witness", None, |bytes| {
                assert_eq!(bytes, b"recorded owner");
                Ok(())
            })
            .unwrap();

        assert_eq!(outcome, TreeRemoval::Complete);
        // Only the retained witness and root remain after the first pass.
        assert_eq!(entries_reclaimed, 2);
        assert!(!root.exists());
    }

    #[test]
    fn refused_verified_witness_reports_zero_progress_and_preserves_payload() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("witness"), b"different owner").unwrap();
        fs::write(root.join("payload"), b"preserve").unwrap();

        let error = PublicPinnedTreeRemoval::open(&root)
            .unwrap()
            .remove_verified_witness_with_progress("witness", None, |_bytes| {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "owner mismatch",
                ))
            })
            .unwrap_err();

        assert_eq!(error.source.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.entries_reclaimed, 0);
        assert_eq!(fs::read(root.join("witness")).unwrap(), b"different owner");
        assert_eq!(fs::read(root.join("payload")).unwrap(), b"preserve");
    }

    #[test]
    fn interrupted_removal_reports_only_successful_unlinks() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let payload = root.join("payload");
        fs::write(&payload, b"remove once").unwrap();

        let (outcome, entries_reclaimed) =
            remove_condemned_tree_with_progress(&root, None, Some(Instant::now())).unwrap();

        assert_eq!(outcome, TreeRemoval::Interrupted);
        assert_eq!(entries_reclaimed, 1);
        assert!(root.is_dir());
        assert!(!payload.exists());
    }

    fn wide_tree(root: &Path, files: usize) {
        fs::create_dir(root).unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        for index in 0..files {
            let parent = if index % 2 == 0 {
                root.to_path_buf()
            } else {
                root.join("nested")
            };
            fs::write(parent.join(format!("file-{index}")), b"0123456789").unwrap();
        }
    }

    #[test]
    fn installed_pacer_rate_limits_every_unlink_of_a_removal() {
        use crate::gc::unattended_pacing::{
            self, FakeClock, PACING_BATCH_ENTRIES, PressureSample, Scripted, UnattendedPacer,
            UnlinkRate,
        };
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let files = PACING_BATCH_ENTRIES as usize * 3;
        wide_tree(&root, files);
        let clock = FakeClock::new();
        let scope = unattended_pacing::install(UnattendedPacer::new(
            UnlinkRate::Limited(PACING_BATCH_ENTRIES),
            Box::new(clock.clone()),
            Box::new(Scripted {
                samples: vec![PressureSample::default()],
                reads: Default::default(),
            }),
        ));

        let (outcome, entries) = remove_condemned_tree_with_progress(&root, None, None).unwrap();
        let summary = unattended_pacing::current_summary(0).unwrap();
        drop(scope);

        assert_eq!(outcome, TreeRemoval::Complete);
        assert!(!root.exists());
        // `files` payload entries plus `nested`, then the root itself.
        assert_eq!(entries, files + 2);
        // Every drained unlink went through the pacer (the root's final
        // rmdir is outside the drain); the rate is one batch per fake
        // second, so three full batches cost three seconds.
        assert_eq!(summary.entries_removed, files as u64 + 1);
        assert_eq!(summary.logical_bytes_removed, files as u64 * 10);
        assert_eq!(clock.slept.get(), std::time::Duration::from_secs(3));
    }

    /// Sustained load (the cache lane and artifact reclaim remove trees
    /// through this path) throttles unattended removal and never stops
    /// it: every batch waits one bounded load wait on top of the rate
    /// limit, and the tree is removed completely.
    #[test]
    fn sustained_load_throttles_unattended_removal_without_stopping_it() {
        use crate::gc::unattended_pacing::{
            self, FakeClock, LOAD_BATCH_WAIT, PACING_BATCH_ENTRIES, PressureSample, Scripted,
            UnattendedPacer, UnlinkRate,
        };
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let files = PACING_BATCH_ENTRIES as usize * 3;
        wide_tree(&root, files);
        let clock = FakeClock::new();
        let scope = unattended_pacing::install(UnattendedPacer::new(
            UnlinkRate::Limited(PACING_BATCH_ENTRIES),
            Box::new(clock.clone()),
            Box::new(Scripted {
                samples: vec![PressureSample {
                    memory_elevated: Some(false),
                    memory_warning: None,
                    load_elevated: Some(true),
                }],
                reads: Default::default(),
            }),
        ));

        let (outcome, entries) = remove_condemned_tree_with_progress(&root, None, None).unwrap();
        let summary = unattended_pacing::current_summary(0).unwrap();
        drop(scope);

        assert_eq!(outcome, TreeRemoval::Complete);
        assert!(!root.exists());
        assert_eq!(entries, files + 2);
        assert_eq!(summary.pressure_yields, 0);
        // Four batches (768 payload entries plus `nested`) each waited
        // once for load; three full batches paid the one-second limit.
        assert_eq!(summary.load_throttled, 4);
        assert_eq!(
            clock.slept.get(),
            LOAD_BATCH_WAIT * 4 + std::time::Duration::from_secs(3)
        );
    }

    #[test]
    fn persistent_pressure_stops_unattended_removal_resumably() {
        use crate::gc::unattended_pacing::{
            self, FakeClock, PressureSample, Scripted, UnattendedPacer, UnlinkRate,
        };
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        wide_tree(&root, 8);
        let clock = FakeClock::new();
        let scope = unattended_pacing::install(UnattendedPacer::new(
            UnlinkRate::Unlimited,
            Box::new(clock.clone()),
            Box::new(Scripted {
                samples: vec![PressureSample {
                    memory_elevated: Some(true),
                    memory_warning: None,
                    load_elevated: None,
                }],
                reads: Default::default(),
            }),
        ));

        let (outcome, entries) = remove_condemned_tree_with_progress(&root, None, None).unwrap();
        drop(scope);

        assert_eq!(outcome, TreeRemoval::Interrupted);
        assert_eq!(entries, 0);
        assert!(root.join("nested").is_dir());
        // Without the pacer the same call is the foreground path and
        // finishes at full speed.
        assert_eq!(
            remove_condemned_tree_with_progress(&root, None, None)
                .unwrap()
                .0,
            TreeRemoval::Complete
        );
        assert!(!root.exists());
    }

    #[test]
    fn deadline_interrupts_after_progress_and_keeps_the_witness() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();
        fs::write(root.join("payload"), b"remove me").unwrap();

        assert_eq!(
            remove_condemned_tree(&root, Some("CACHEDIR.TAG"), Some(Instant::now())).unwrap(),
            TreeRemoval::Interrupted
        );
        assert!(root.join("CACHEDIR.TAG").is_file());
        assert!(!root.join("payload").exists());
    }

    #[test]
    fn expired_deadline_does_not_descend_an_arbitrary_directory_chain() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();
        let mut leaf = root.clone();
        for depth in 0..40 {
            leaf.push(format!("d{depth}"));
            fs::create_dir(&leaf).unwrap();
        }
        fs::write(leaf.join("payload"), b"preserve").unwrap();

        let mut directory_opens = 0;
        let mut before_directory_open = || {
            directory_opens += 1;
            Ok(())
        };
        let result = remove_with_hook(
            &root,
            Some("CACHEDIR.TAG"),
            Some(Instant::now()),
            &mut before_directory_open,
        )
        .unwrap();

        assert_eq!(result, TreeRemoval::Interrupted);
        assert_eq!(
            directory_opens, 1,
            "do not descend after the budget expires"
        );
        assert_eq!(fs::read(root.join("CACHEDIR.TAG")).unwrap(), b"witness");
        assert_eq!(fs::read(leaf.join("payload")).unwrap(), b"preserve");
    }

    #[test]
    fn repeated_refills_restore_witness_and_never_report_complete_early() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"validated witness bytes").unwrap();
        let mut refills = 0;
        let mut before_directory_open = || Ok(());
        let mut after_witness_unlink = || {
            refills += 1;
            fs::write(root.join(format!("late-{refills}")), b"concurrent refill")?;
            Ok(())
        };

        let error = remove_with_hooks(
            &root,
            Some("CACHEDIR.TAG"),
            None,
            &mut before_directory_open,
            &mut after_witness_unlink,
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::DirectoryNotEmpty);
        assert_eq!(refills, TREE_REMOVAL_ATTEMPTS);
        assert_eq!(
            fs::read(root.join("CACHEDIR.TAG")).unwrap(),
            b"validated witness bytes"
        );
        assert_eq!(
            fs::read(root.join(format!("late-{refills}"))).unwrap(),
            b"concurrent refill"
        );
    }

    #[test]
    fn witness_restore_never_overwrites_a_writer_replacement() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"original witness").unwrap();
        fs::write(outside.join("keep.txt"), b"outside data").unwrap();
        let mut before_directory_open = || Ok(());
        let mut after_witness_unlink = || {
            symlink(outside.join("keep.txt"), root.join("CACHEDIR.TAG"))?;
            Ok(())
        };

        let error = remove_with_hooks(
            &root,
            Some("CACHEDIR.TAG"),
            None,
            &mut before_directory_open,
            &mut after_witness_unlink,
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
        assert!(
            fs::symlink_metadata(root.join("CACHEDIR.TAG"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn oversized_witness_is_refused_before_tree_mutation() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let witness = File::create(root.join("manifest.json")).unwrap();
        witness.set_len(MAX_WITNESS_RESTORE_BYTES + 1).unwrap();
        fs::write(root.join("payload"), b"preserve before refusal").unwrap();

        let error = remove_condemned_tree(&root, Some("manifest.json"), None).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            fs::read(root.join("payload")).unwrap(),
            b"preserve before refusal"
        );
        assert_eq!(
            fs::metadata(root.join("manifest.json")).unwrap().len(),
            MAX_WITNESS_RESTORE_BYTES + 1
        );
    }

    #[test]
    fn ordinary_tree_removal_unlinks_symlink_without_following_target() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"outside data").unwrap();
        symlink(&outside, root.join("linked")).unwrap();

        assert_eq!(
            remove_condemned_tree(&root, None, None).unwrap(),
            TreeRemoval::Complete
        );
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"outside data");
    }

    #[test]
    fn rescans_use_a_fresh_directory_offset() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("first"), b"one").unwrap();
        let root_handle = File::open(&root).unwrap();

        let mut first_scan = DirectoryEntries::open(root_handle.as_raw_fd()).unwrap();
        while first_scan.next_name().unwrap().is_some() {}
        drop(first_scan);
        fs::write(root.join("appeared-during-retry"), b"two").unwrap();

        let mut retry_scan = DirectoryEntries::open(root_handle.as_raw_fd()).unwrap();
        let mut names = Vec::new();
        while let Some(name) = retry_scan.next_name().unwrap() {
            names.push(name);
        }
        assert!(names.contains(&OsString::from("appeared-during-retry")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mount_identity_distinguishes_procfs_when_mounted() {
        let proc_root = match File::open("/proc") {
            Ok(directory) => directory,
            Err(_) => return,
        };
        let root = File::open("/").unwrap();
        let proc_identity = mount_identity(proc_root.as_raw_fd()).unwrap();
        let root_identity = mount_identity(root.as_raw_fd()).unwrap();
        assert_ne!(proc_identity, root_identity);

        match PinnedTreeRemoval::open(Path::new("/proc")) {
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
            Ok(_) => panic!("refused to pin a mount point as a deletion root"),
        }
    }

    #[test]
    fn missing_leaf_is_complete_but_missing_parent_is_not() {
        let temp = tempdir().unwrap();
        let missing_leaf = temp.path().join("missing-leaf");
        assert_eq!(
            remove_condemned_tree(&missing_leaf, None, None).unwrap(),
            TreeRemoval::Complete
        );

        let missing_parent = temp.path().join("missing-parent").join("root");
        let error = remove_condemned_tree(&missing_parent, None, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn refuses_an_arbitrary_symlinked_parent() {
        let temp = tempdir().unwrap();
        let outside = temp.path().join("outside");
        let alias = temp.path().join("alias");
        fs::create_dir(&outside).unwrap();
        fs::create_dir(outside.join("root")).unwrap();
        fs::write(outside.join("root/CACHEDIR.TAG"), b"witness").unwrap();
        symlink(&outside, &alias).unwrap();

        let error =
            remove_condemned_tree(&alias.join("root"), Some("CACHEDIR.TAG"), None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            fs::read(outside.join("root/CACHEDIR.TAG")).unwrap(),
            b"witness"
        );
    }

    #[test]
    fn witness_must_be_a_single_path_component() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("CACHEDIR.TAG"), b"witness").unwrap();

        let error = remove_condemned_tree(&root, Some("nested/CACHEDIR.TAG"), None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(root.join("CACHEDIR.TAG")).unwrap(), b"witness");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn accepts_the_known_tmp_alias_without_following_other_symlinks() {
        let canonical_tmp = std::fs::canonicalize("/tmp").unwrap();
        if canonical_tmp != Path::new("/private/tmp") {
            return;
        }
        let temp = tempfile::tempdir_in(&canonical_tmp).unwrap();
        let alias_parent = Path::new("/tmp").join(temp.path().file_name().unwrap());
        let root = alias_parent.join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("payload"), b"remove me").unwrap();

        assert_eq!(
            remove_condemned_tree(&root, None, None).unwrap(),
            TreeRemoval::Complete
        );
        assert!(!root.exists());
    }
}
