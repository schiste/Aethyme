//! Beginning, polling and finishing one inventory scan.

use super::*;

impl<'a> InventoryScan<'a> {
    pub(in crate::resources) fn begin(
        root: &'a PinnedManagedStorageRoot,
        limits: ScanLimits,
    ) -> Result<Self, HostResourceError> {
        use super::super::open_absolute_directory_nofollow;

        let parent_fd = open_absolute_directory_nofollow(root.parent())?;
        let leaf_c = super::super::cstring_from_os(root.leaf())?;
        let parent_before = super::super::fstat(parent_fd.as_raw_fd(), root.parent())?;
        let leaf_path = root.parent().join(root.leaf());
        let initial_root_stat = match super::super::stat_at(
            parent_fd.as_raw_fd(),
            &leaf_c,
            libc::AT_SYMLINK_NOFOLLOW,
        ) {
            Ok(stat) => Some(stat),
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => None,
            Err(source) => {
                return Err(HostResourceError::Io {
                    path: leaf_path.clone(),
                    source,
                });
            }
        };
        let expected_device = super::super::parse_filesystem_identity(root.filesystem_id())?;
        if super::super::device_id(&parent_before) != expected_device
            || super::super::device_id(&parent_before) != root.parent_identity().0
            || parent_before.st_ino != root.parent_identity().1
        {
            return Err(managed_storage_refusal(
                "managed_storage_filesystem_changed",
                "managed root parent identity or filesystem changed after owner creation",
            ));
        }

        let mut scanner = TreeScanner::new(expected_device, limits, Instant::now());
        let mut root_instance_id = None;
        if let Some(root_stat) = initial_root_stat.as_ref() {
            if super::super::file_type(root_stat) != libc::S_IFDIR
                || super::super::device_id(root_stat) != expected_device
            {
                return Err(managed_storage_refusal(
                    "managed_storage_root_invalid",
                    "managed root must remain a directory on the owner's filesystem",
                ));
            }
            let root_fd =
                super::super::openat_directory(parent_fd.as_raw_fd(), &leaf_c, &leaf_path)?;
            let opened_stat = super::super::fstat(root_fd.as_raw_fd(), &leaf_path)?;
            super::super::ensure_same_identity(
                root_stat,
                &opened_stat,
                "managed root changed while it was being opened",
            )?;
            root_instance_id = Some(format!(
                "unix-inode-v1:{}:{}",
                opened_stat.st_dev, opened_stat.st_ino
            ));
            scanner.push_directory(root_fd, leaf_path.clone(), 0, Some(&opened_stat))?;
        }

        Ok(Self {
            root,
            parent_fd,
            parent_before,
            leaf_c,
            leaf_path,
            initial_root_stat,
            root_instance_id,
            scanner,
            finished: false,
        })
    }

    /// Perform at most `work_budget` directory-read/queue or entry-visit
    /// operations. Ordered names use a bounded min-heap, so a poll never
    /// performs an unbounded whole-directory sort.
    ///
    /// `Pending` retains every open descriptor and traversal position. A
    /// caller holding a host lease must renew it between polls as needed.
    pub(in crate::resources) fn poll(
        &mut self,
        work_budget: usize,
    ) -> Result<InventoryScanPoll, HostResourceError> {
        if self.finished {
            return Err(super::super::scan_refusal(
                "managed inventory scan was polled after completion or refusal",
            ));
        }
        if work_budget == 0 {
            self.finished = true;
            return Err(super::super::scan_refusal(
                "managed inventory poll work budget must be positive",
            ));
        }

        match self.poll_steps(work_budget) {
            Ok(result) => Ok(result),
            Err(error) => {
                // A failed step may already have popped a name or consumed a
                // directory entry. Never let a later poll complete a receipt
                // from that partially advanced state.
                self.finished = true;
                Err(error)
            }
        }
    }

    fn poll_steps(&mut self, work_budget: usize) -> Result<InventoryScanPoll, HostResourceError> {
        let mut work = 0;
        while work < work_budget {
            self.scanner.check_deadline(&self.leaf_path)?;
            if !self.scanner.poll_one()? {
                let tree = self.finish()?;
                self.finished = true;
                return Ok(InventoryScanPoll::Complete(tree));
            }
            work += 1;
        }
        self.scanner.check_deadline(&self.leaf_path)?;
        Ok(InventoryScanPoll::Pending)
    }

    fn finish(&mut self) -> Result<TreeInventory, HostResourceError> {
        use super::super::open_absolute_directory_nofollow;

        let parent_after = super::super::fstat(self.parent_fd.as_raw_fd(), self.root.parent())?;
        let named_parent_fd = open_absolute_directory_nofollow(self.root.parent())?;
        let named_parent_after =
            super::super::fstat(named_parent_fd.as_raw_fd(), self.root.parent())?;
        if !super::super::same_identity(&self.parent_before, &parent_after)
            || !super::super::same_identity(&self.parent_before, &named_parent_after)
        {
            return Err(super::super::scan_refusal(
                "managed root parent changed during inventory",
            ));
        }

        match self.initial_root_stat.as_ref() {
            Some(opened_stat) => {
                let named_after = super::super::stat_at(
                    self.parent_fd.as_raw_fd(),
                    &self.leaf_c,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|source| HostResourceError::Io {
                    path: self.leaf_path.clone(),
                    source,
                })?;
                super::super::ensure_same_identity(
                    opened_stat,
                    &named_after,
                    "managed root name changed during inventory",
                )?;
            }
            None => match super::super::stat_at(
                self.parent_fd.as_raw_fd(),
                &self.leaf_c,
                libc::AT_SYMLINK_NOFOLLOW,
            ) {
                Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {}
                _ => {
                    return Err(super::super::scan_refusal(
                        "managed root appeared during absent-root inventory",
                    ));
                }
            },
        }

        let mut receipt_hash = self.scanner.digest.clone();
        receipt_hash.update(self.root.parent().as_os_str().as_bytes());
        receipt_hash.update(self.root.leaf().as_bytes());
        receipt_hash.update(self.scanner.allocated_bytes.to_le_bytes());
        receipt_hash.update((self.scanner.entry_count as u64).to_le_bytes());
        if let Some(root_instance_id) = &self.root_instance_id {
            receipt_hash.update(root_instance_id.as_bytes());
        }
        Ok(TreeInventory {
            allocated_bytes: self.scanner.allocated_bytes,
            root_instance_id: self.root_instance_id.clone(),
            entry_count: self.scanner.entry_count.max(1),
            inventory_digest: format!("{:x}", receipt_hash.finalize()),
            root_present: self.initial_root_stat.is_some(),
        })
    }
}
