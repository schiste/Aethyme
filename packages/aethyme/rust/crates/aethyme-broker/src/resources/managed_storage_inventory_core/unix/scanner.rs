//! The traversal of one tree.

use super::*;

impl TreeScanner {
    pub(super) fn new(device: u64, limits: ScanLimits, started_at: Instant) -> Self {
        Self {
            device,
            limits,
            deadline: started_at + limits.max_duration,
            entry_count: 0,
            pending_entries: 0,
            allocated_bytes: 0,
            seen_inodes: HashSet::new(),
            digest: Sha256::new(),
            frames: Vec::new(),
        }
    }

    pub(super) fn push_directory(
        &mut self,
        fd: OwnedFd,
        path: PathBuf,
        depth: usize,
        expected: Option<&libc::stat>,
    ) -> Result<(), HostResourceError> {
        if depth > self.limits.max_depth {
            return Err(super::super::scan_refusal("directory depth limit exceeded"));
        }
        self.check_deadline(&path)?;
        let dir_stat = super::super::fstat(fd.as_raw_fd(), &path)?;
        if super::super::device_id(&dir_stat) != self.device
            || super::super::file_type(&dir_stat) != libc::S_IFDIR
        {
            return Err(super::super::scan_refusal(
                "directory crossed filesystem or changed type",
            ));
        }
        if expected.is_some_and(|expected| !super::super::same_identity(expected, &dir_stat)) {
            return Err(super::super::scan_refusal(
                "directory identity changed before enumeration",
            ));
        }
        self.count_stat(&dir_stat, b".")?;

        // SAFETY: `fd` is the live directory descriptor checked above;
        // `fcntl` duplicates it and returns either an owned descriptor or -1.
        let duplicate = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if duplicate < 0 {
            return Err(super::super::io_failure(&path));
        }
        // SAFETY: `duplicate` is fresh; `fdopendir` takes ownership on
        // success, and the error path below closes it.
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            // SAFETY: `fdopendir` failed and did not take ownership.
            unsafe { libc::close(duplicate) };
            return Err(super::super::io_failure(&path));
        }
        self.frames.push(DirectoryFrame {
            fd,
            stream: Some(DirectoryStream(stream)),
            path,
            depth,
            initial_stat: dir_stat,
            names: BinaryHeap::new(),
            enumerated: false,
        });
        Ok(())
    }

    pub(super) fn poll_one(&mut self) -> Result<bool, HostResourceError> {
        let Some(frame_index) = self.frames.len().checked_sub(1) else {
            return Ok(false);
        };
        let path = self.frames[frame_index].path.clone();
        self.check_deadline(&path)?;

        if !self.frames[frame_index].enumerated {
            let next_name = self.frames[frame_index].next_name()?;
            match next_name {
                Some(name) if name == b"." || name == b".." => {}
                Some(name) => {
                    if self
                        .entry_count
                        .checked_add(self.pending_entries)
                        .and_then(|count| count.checked_add(1))
                        .is_none_or(|count| count > self.limits.max_entries)
                    {
                        return Err(super::super::scan_refusal("entry limit exceeded"));
                    }
                    self.pending_entries += 1;
                    self.frames[frame_index].names.push(Reverse(name));
                }
                None => {
                    let frame = &mut self.frames[frame_index];
                    frame.stream = None;
                    frame.enumerated = true;
                }
            }
            self.check_deadline(&path)?;
            return Ok(true);
        }

        if let Some(Reverse(name_bytes)) = self.frames[frame_index].names.pop() {
            self.pending_entries -= 1;
            let name = CString::new(name_bytes).map_err(|_| {
                super::super::scan_refusal("directory entry contained an invalid NUL")
            })?;
            let parent_fd = self.frames[frame_index].fd.as_raw_fd();
            let parent_path = self.frames[frame_index].path.clone();
            let depth = self.frames[frame_index].depth;
            let child_stat = super::super::stat_at(parent_fd, &name, libc::AT_SYMLINK_NOFOLLOW)
                .map_err(|_| {
                    super::super::scan_refusal(
                        "entry metadata could not be read without following links",
                    )
                })?;
            if super::super::device_id(&child_stat) != self.device {
                return Err(super::super::scan_refusal(
                    "entry crossed onto another filesystem",
                ));
            }
            let child_path = parent_path.join(OsStr::from_bytes(name.as_bytes()));
            if super::super::file_type(&child_stat) == libc::S_IFDIR {
                let child = super::super::openat_directory(parent_fd, &name, &child_path)?;
                let opened_stat = super::super::fstat(child.as_raw_fd(), &child_path)?;
                super::super::ensure_same_identity(
                    &child_stat,
                    &opened_stat,
                    "directory entry changed while opening",
                )?;
                self.push_directory(child, child_path, depth + 1, Some(&opened_stat))?;
            } else {
                self.count_stat(&child_stat, name.as_bytes())?;
                if super::super::file_type(&child_stat) == libc::S_IFREG {
                    let child = super::super::openat_regular(parent_fd, &name, &child_path)?;
                    let opened_stat = super::super::fstat(child.as_raw_fd(), &child_path)?;
                    super::super::ensure_same_identity(
                        &child_stat,
                        &opened_stat,
                        "regular file changed while opening",
                    )?;
                }
            }
            return Ok(true);
        }

        let frame = self.frames.pop().expect("the last frame was present");
        let after = super::super::fstat(frame.fd.as_raw_fd(), &frame.path)?;
        if !super::super::same_identity(&frame.initial_stat, &after) {
            return Err(super::super::scan_refusal(
                "directory changed during inventory",
            ));
        }
        Ok(true)
    }

    fn count_stat(&mut self, stat: &libc::stat, name: &[u8]) -> Result<(), HostResourceError> {
        if self
            .seen_inodes
            .insert((super::super::device_id(stat), stat.st_ino))
        {
            let blocks = u64::try_from(stat.st_blocks)
                .map_err(|_| super::super::scan_refusal("negative allocated block count"))?;
            let bytes = blocks
                .checked_mul(512)
                .ok_or_else(|| super::super::scan_refusal("allocated byte count overflowed"))?;
            self.allocated_bytes = self.allocated_bytes.checked_add(bytes).ok_or_else(|| {
                super::super::scan_refusal("total allocated byte count overflowed")
            })?;
        }
        self.entry_count = self
            .entry_count
            .checked_add(1)
            .ok_or_else(|| super::super::scan_refusal("entry count overflowed"))?;
        self.digest.update((name.len() as u64).to_le_bytes());
        self.digest.update(name);
        self.digest
            .update(super::super::device_id(stat).to_le_bytes());
        self.digest.update(stat.st_ino.to_le_bytes());
        self.digest.update((stat.st_mode as u64).to_le_bytes());
        self.digest.update(stat.st_size.to_le_bytes());
        self.digest.update(stat.st_blocks.to_le_bytes());
        if self.entry_count > self.limits.max_entries {
            return Err(super::super::scan_refusal("entry limit exceeded"));
        }
        Ok(())
    }
}
