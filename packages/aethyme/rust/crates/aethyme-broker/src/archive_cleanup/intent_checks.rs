//! Validating, encoding and decoding an intent.

use super::*;

impl ArchiveCleanupIntent {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.schema_version != ARCHIVE_CLEANUP_INTENT_SCHEMA_VERSION
            || self.policy_version != ARCHIVE_CLEANUP_POLICY_VERSION
        {
            return Err("archive cleanup intent schema or policy version is unsupported".into());
        }
        if self.session_id <= 0
            || !safe_key(&self.repository_key)
            || !absolute_path(&self.repository_root)
            || !absolute_path(&self.worktree_path)
            || !absolute_path(&self.archive_path)
            || !valid_git_oid(&self.head)
            || !valid_git_oid(&self.branch_tip)
            || !valid_sha256(&self.plan_digest)
            || !valid_sha256(&self.archive_manifest_sha256)
            || !valid_sha256(&self.ignored_policy_sha256)
            || !crate::root_generation::valid_digest(&self.root_generation_sha256)
            || !valid_sha256(&self.mount_identity_sha256)
            || self.branch_ref.is_empty()
            || self.branch_ref.contains('\0')
            || !absolute_path(&self.git_admin_path)
            || !absolute_path(&self.git_common_path)
            || self.worktree_device == 0
            || self.worktree_inode == 0
            || self.git_pointer_device == 0
            || self.git_pointer_inode == 0
            || self.git_admin_device == 0
            || self.git_admin_inode == 0
            || self.git_common_device == 0
            || self.git_common_inode == 0
        {
            return Err("archive cleanup intent identity is incomplete or malformed".into());
        }
        if self.residual_entries.len() > MAX_RESIDUAL_ENTRIES {
            return Err("archive cleanup residual manifest exceeds its entry bound".into());
        }
        if self.disposable_ignored_directory_roots.len() > MAX_DISPOSABLE_ROOTS {
            return Err("archive cleanup disposable-root list exceeds its entry bound".into());
        }
        let identity_string_bytes = [
            self.repository_key.as_str(),
            self.repository_root.as_str(),
            self.worktree_path.as_str(),
            self.branch_ref.as_str(),
            self.branch_tip.as_str(),
            self.head.as_str(),
            self.plan_digest.as_str(),
            self.archive_path.as_str(),
            self.archive_manifest_sha256.as_str(),
            self.ignored_policy_sha256.as_str(),
            self.root_generation_sha256.as_str(),
            self.git_admin_path.as_str(),
            self.git_common_path.as_str(),
            self.mount_identity_sha256.as_str(),
        ]
        .into_iter()
        .try_fold(0usize, |total, value| total.checked_add(value.len()))
        .ok_or_else(|| "archive cleanup identity byte count overflows".to_owned())?;
        if identity_string_bytes > MAX_IDENTITY_STRING_BYTES {
            return Err("archive cleanup identity fields exceed their byte bound".into());
        }

        let mut total_path_bytes = 0usize;
        let mut total_path_components = 0usize;
        let mut previous: Option<&str> = None;
        for entry in &self.residual_entries {
            if !contained_relative_path(&entry.path)
                || entry.path.len() > MAX_RELATIVE_PATH_BYTES
                || entry.device == 0
                || entry.inode == 0
                || entry.mode & !0o7777 != 0
            {
                return Err(format!(
                    "archive cleanup residual path {:?} has an invalid identity",
                    entry.path
                ));
            }
            total_path_bytes = total_path_bytes
                .checked_add(entry.path.len())
                .ok_or_else(|| "archive cleanup path-byte count overflows".to_owned())?;
            if total_path_bytes > MAX_RESIDUAL_PATH_BYTES {
                return Err("archive cleanup residual manifest exceeds its path-byte bound".into());
            }
            add_path_components(&mut total_path_components, &entry.path)?;
            if previous.is_some_and(|prior| prior >= entry.path.as_str()) {
                return Err("archive cleanup residual paths are not unique and sorted".into());
            }
            let valid_content = match entry.kind {
                ArchiveCleanupResidualKind::RegularFile | ArchiveCleanupResidualKind::Symlink => {
                    entry.sha256.as_deref().is_some_and(valid_sha256)
                }
                ArchiveCleanupResidualKind::Directory => entry.bytes == 0 && entry.sha256.is_none(),
            };
            if !valid_content {
                return Err(format!(
                    "archive cleanup residual path {:?} has an invalid content identity",
                    entry.path
                ));
            }
            previous = Some(&entry.path);
        }

        let mut previous_root: Option<&str> = None;
        for root in &self.disposable_ignored_directory_roots {
            if !contained_relative_path(root)
                || root.len() > MAX_RELATIVE_PATH_BYTES
                || previous_root.is_some_and(|prior| prior >= root.as_str())
            {
                return Err("archive cleanup disposable roots are malformed or unsorted".into());
            }
            total_path_bytes = total_path_bytes
                .checked_add(root.len())
                .ok_or_else(|| "archive cleanup path-byte count overflows".to_owned())?;
            if total_path_bytes > MAX_RESIDUAL_PATH_BYTES {
                return Err("archive cleanup residual manifest exceeds its path-byte bound".into());
            }
            add_path_components(&mut total_path_components, root)?;
            previous_root = Some(root);
        }

        // Index path ancestry once instead of comparing every disposable root
        // with every residual entry. The component-count bound above keeps
        // both these indexes and their construction work finite before they
        // are allocated.
        let mut residual_path_prefixes = BTreeSet::new();
        let mut residual_non_directory_paths = BTreeSet::new();
        for entry in &self.residual_entries {
            residual_path_prefixes.insert(entry.path.as_str());
            for (index, _) in entry.path.match_indices('/') {
                residual_path_prefixes.insert(&entry.path[..index]);
            }
            if entry.kind != ArchiveCleanupResidualKind::Directory {
                residual_non_directory_paths.insert(entry.path.as_str());
            }
        }

        let mut disposable_roots = BTreeSet::new();
        for root in &self.disposable_ignored_directory_roots {
            if residual_path_prefixes.contains(root.as_str()) {
                return Err(format!(
                    "archive cleanup residual manifest overlaps disposable directory {root:?}"
                ));
            }
            for (index, _) in root.match_indices('/') {
                let ancestor = &root[..index];
                if disposable_roots.contains(ancestor) {
                    return Err("archive cleanup disposable roots overlap".into());
                }
                if residual_non_directory_paths.contains(ancestor) {
                    return Err(format!(
                        "archive cleanup residual manifest overlaps disposable directory {root:?}"
                    ));
                }
            }
            disposable_roots.insert(root.as_str());
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)
            .map_err(|error| format!("cannot encode archive cleanup intent: {error}"))?;
        if bytes.len() as u64 > MAX_INTENT_FILE_BYTES {
            return Err("archive cleanup intent exceeds its encoded byte bound".into());
        }
        Ok(bytes)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_INTENT_FILE_BYTES {
            return Err("archive cleanup intent exceeds its read byte bound".into());
        }
        let intent: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("cannot decode archive cleanup intent: {error}"))?;
        intent.validate()?;
        Ok(intent)
    }
}
