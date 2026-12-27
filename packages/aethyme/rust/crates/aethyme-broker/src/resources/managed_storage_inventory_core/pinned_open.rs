//! Pinning a managed storage root.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl PinnedManagedStorageRoot {
    pub(in crate::resources) fn new(
        preparation_cache_root: &Path,
        repository: &str,
        materialization: &str,
    ) -> Result<Self, HostResourceError> {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStrExt as _;

        let path = preparation_cache_root
            .join(repository)
            .join(materialization);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|source| HostResourceError::Io {
                    path: PathBuf::from("."),
                    source,
                })?
                .join(path)
        };
        let leaf = absolute.file_name().ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_root_invalid",
                "managed root must name a directory below a parent",
            )
        })?;
        if leaf == "." || leaf == ".." {
            return Err(managed_storage_refusal(
                "managed_storage_root_invalid",
                "managed root leaf cannot be dot or dot-dot",
            ));
        }
        let canonical_store = std::fs::canonicalize(preparation_cache_root).map_err(|source| {
            HostResourceError::Io {
                path: preparation_cache_root.to_path_buf(),
                source,
            }
        })?;
        let store_fd = open_absolute_directory_nofollow(&canonical_store)?;
        let store_stat = fstat(store_fd.as_raw_fd(), &canonical_store)?;
        if file_type(&store_stat) != libc::S_IFDIR {
            return Err(managed_storage_refusal(
                "managed_storage_root_invalid",
                "preparation cache root must resolve to a directory",
            ));
        }
        let repository_name = std::ffi::CString::new(repository)
            .map_err(|_| scan_refusal("repository identity contained an invalid NUL"))?;
        let repository_stat = match stat_at(
            store_fd.as_raw_fd(),
            &repository_name,
            libc::AT_SYMLINK_NOFOLLOW,
        ) {
            Ok(stat) if file_type(&stat) == libc::S_IFDIR && stat.st_dev == store_stat.st_dev => {
                stat
            }
            Ok(_) => {
                return Err(managed_storage_refusal(
                    "managed_storage_repository_root_invalid",
                    "repository cache root must be a non-symlink directory on the preparation-cache filesystem",
                ));
            }
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
                return Err(managed_storage_refusal(
                    "managed_storage_repository_root_missing",
                    "repository cache root must be created under its exact exclusive lease before reserving a materialization",
                ));
            }
            Err(source) => {
                return Err(HostResourceError::Io {
                    path: canonical_store.join(repository),
                    source,
                });
            }
        };
        let repository_fd = openat_directory(
            store_fd.as_raw_fd(),
            &repository_name,
            &canonical_store.join(repository),
        )?;
        let opened_repository_stat =
            fstat(repository_fd.as_raw_fd(), &canonical_store.join(repository))?;
        if !same_identity(&repository_stat, &opened_repository_stat) {
            return Err(scan_refusal(
                "repository cache root changed while it was being opened",
            ));
        }
        let canonical_parent = canonical_store.join(repository);
        let parent_fd = open_absolute_directory_nofollow(&canonical_parent)?;
        let parent_stat = fstat(parent_fd.as_raw_fd(), &canonical_parent)?;
        if !same_identity(&opened_repository_stat, &parent_stat) {
            return Err(scan_refusal(
                "repository cache root changed while its parent binding was established",
            ));
        }
        let leaf_string = leaf.to_os_string();
        let leaf_c = cstring_from_os(&leaf_string)?;
        match stat_at(parent_fd.as_raw_fd(), &leaf_c, libc::AT_SYMLINK_NOFOLLOW) {
            Ok(stat) if file_type(&stat) == libc::S_IFDIR && stat.st_dev == parent_stat.st_dev => {}
            Ok(_) => {
                return Err(managed_storage_refusal(
                    "managed_storage_root_invalid",
                    "existing managed root must be a non-symlink directory on its parent filesystem",
                ));
            }
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {}
            Err(source) => {
                return Err(HostResourceError::Io {
                    path: canonical_parent.join(&leaf_string),
                    source,
                });
            }
        }

        let mut path_bytes = canonical_parent.as_os_str().as_bytes().to_vec();
        path_bytes.push(b'/');
        path_bytes.extend_from_slice(leaf_string.as_bytes());
        let mut hash = Sha256::new();
        hash.update(b"aethyme-managed-storage-root-v1\0");
        hash.update(&path_bytes);
        let identity = format!("path-v1:{:x}", hash.finalize());
        let filesystem_id = filesystem_identity(device_id(&parent_stat));
        Ok(Self {
            parent: canonical_parent,
            leaf: leaf_string,
            materialization: materialization.to_owned(),
            parent_device: device_id(&parent_stat),
            parent_inode: parent_stat.st_ino as u64,
            identity,
            filesystem_id,
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl PinnedManagedStorageRoot {
    pub(in crate::resources) fn new(
        _preparation_cache_root: &Path,
        _repository: &str,
        _materialization: &str,
    ) -> Result<Self, HostResourceError> {
        Err(managed_storage_refusal(
            "managed_storage_inventory_unsupported",
            "bounded managed-storage inventory is currently supported only on macOS and Linux",
        ))
    }
}
