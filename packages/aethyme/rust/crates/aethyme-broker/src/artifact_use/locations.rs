//! Resolving the marker layout of a checkout and locking it.

use super::*;

impl ArtifactUseLocations {
    pub(super) fn resolve(primary_root: &Path, checkout_root: &Path) -> io::Result<Self> {
        let primary_root = primary_root.canonicalize()?;
        let checkout_root = checkout_root.canonicalize()?;
        let primary_identity = directory_identity(&primary_root)?;
        let primary_volume_uuid = capture_stable_volume_uuid(&primary_root, &primary_identity);
        let checkout_identity = directory_identity(&checkout_root)?;
        let checkout_volume_uuid = capture_stable_volume_uuid(&checkout_root, &checkout_identity);
        let checkout_key = checkout_key(&checkout_root)?;

        let run_dir = super::super::repository_runtime_directory(&primary_root)?;
        let runtime_dir = run_dir.join("artifact-use");
        super::super::ensure_real_directory(&runtime_dir)?;
        let canonical_runtime = runtime_dir.canonicalize()?;
        if canonical_runtime != runtime_dir || !canonical_runtime.starts_with(&run_dir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "artifact-use runtime directory is not a real directory under the primary repository: {}",
                    runtime_dir.display()
                ),
            ));
        }

        Ok(Self {
            primary_root,
            primary_identity,
            primary_volume_uuid,
            checkout_root,
            checkout_identity,
            checkout_volume_uuid,
            layout_lock_path: runtime_dir.join(format!("{checkout_key}.init.lock")),
            lock_path: runtime_dir.join(format!("{checkout_key}.lock")),
            marker_dir: runtime_dir.join(format!("{checkout_key}.markers")),
            checkout_key,
            runtime_dir,
        })
    }

    pub(super) fn require_unchanged(&self) -> io::Result<()> {
        let current = Self::resolve(&self.primary_root, &self.checkout_root)?;
        if current != *self {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use primary or checkout root changed while its lock was acquired",
            ));
        }
        Ok(())
    }

    /// Initialize the persistent lock and marker layout under a short
    /// per-checkout exclusive lock. Marker storage is created and synced
    /// before the producer lock appears; a pre-existing producer lock with a
    /// missing marker directory is retained as unknown evidence.
    pub(super) fn initialize_layout(&self, wait: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + wait;
        let mut removed_retries = 0_u32;
        let layout_lock = loop {
            let file = super::super::open_lock_file_nofollow(&self.layout_lock_path)?;
            if let Err(error) = super::super::verify_named_lock_file(&self.layout_lock_path, &file)
            {
                if layout_removed_underfoot(
                    &error,
                    &self.layout_lock_path,
                    &file,
                    &mut removed_retries,
                ) {
                    continue;
                }
                return Err(error);
            }
            match super::super::ExclusiveFileLock::try_acquire(file)? {
                Some(lock) => {
                    // A reconciler unlinks the init lock last, while it holds
                    // it. A waiter that wakes on that removed inode retries
                    // against the path rather than being refused.
                    match super::super::verify_named_lock_file(&self.layout_lock_path, &lock.file) {
                        Ok(()) => break lock,
                        Err(error)
                            if layout_removed_underfoot(
                                &error,
                                &self.layout_lock_path,
                                &lock.file,
                                &mut removed_retries,
                            ) =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                }
                None if Instant::now() >= deadline => return Ok(false),
                None => thread::sleep(
                    ARTIFACT_LAYOUT_LOCK_POLL
                        .min(deadline.saturating_duration_since(Instant::now())),
                ),
            }
        };
        self.require_unchanged()?;
        let lock_preexisted = path_exists(&self.lock_path)?;
        self.ensure_marker_dir_for_producer(lock_preexisted)?;
        let file = super::super::open_lock_file_nofollow(&self.lock_path)?;
        super::super::verify_named_lock_file(&self.lock_path, &file)?;
        self.sync_runtime_directory_chain()?;
        self.require_unchanged()?;
        drop(layout_lock);
        Ok(true)
    }

    /// Initialize the layout, then take the checkout lock shared without
    /// waiting. The lock file is opened without creating it: a layout removal
    /// between initialization and this open makes the open fail `NotFound`,
    /// and the layout is initialized again, so a producer never creates a lock
    /// with no marker directory beside it. A lock removed after it was opened
    /// fails the named-file check the same way and is retried.
    pub(super) fn acquire_shared_checkout_lock(
        &self,
        layout_wait: Duration,
    ) -> io::Result<super::super::SharedFileLock> {
        for _ in 0..LAYOUT_REINITIALIZE_ATTEMPTS {
            if !self.initialize_layout(layout_wait)? {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "artifact-use layout is being initialized; retry producer admission",
                ));
            }
            run_after_layout_initialized_hook();
            let file = match super::super::open_existing_lock_file_nofollow(&self.lock_path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let lock = super::super::SharedFileLock::try_acquire(file)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "checkout artifact use is reserved; retry producer admission",
                )
            })?;
            match super::super::verify_named_lock_file(&self.lock_path, &lock.file) {
                Ok(()) => return Ok(lock),
                Err(error) if lock_path_replaced(&self.lock_path, &lock.file, &error) => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "artifact-use layout was removed while admission opened it; retry producer admission",
        ))
    }
}
