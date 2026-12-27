//! The exclusive checkout lock and creating marker directories.

use super::*;

impl ArtifactUseLocations {
    /// Initialize the layout, then try the checkout lock exclusively without
    /// waiting. `None` means the layout is busy, the lock is held, or the
    /// layout was removed while this opened it: the caller reports contention
    /// and tries again later. Opens the lock without creating it, for the
    /// reason given on [`Self::acquire_shared_checkout_lock`].
    pub(super) fn try_exclusive_checkout_lock(
        &self,
    ) -> io::Result<Option<super::super::ExclusiveFileLock>> {
        if !self.initialize_layout(Duration::ZERO)? {
            return Ok(None);
        }
        run_after_layout_initialized_hook();
        let file = match super::super::open_existing_lock_file_nofollow(&self.lock_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(lock) = super::super::ExclusiveFileLock::try_acquire(file)? else {
            return Ok(None);
        };
        match super::super::verify_named_lock_file(&self.lock_path, &lock.file) {
            Ok(()) => Ok(Some(lock)),
            Err(error) if lock_path_replaced(&self.lock_path, &lock.file, &error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Persist the complete runtime-directory path and its entries before a
    /// producer marker can authorize any managed writes.
    pub(super) fn sync_runtime_directory_chain(&self) -> io::Result<()> {
        let state_dir = self.primary_root.join(".aethyme");
        let run_dir = state_dir.join("run");
        sync_directory(&self.runtime_dir)?;
        sync_directory(&run_dir)?;
        sync_directory(&state_dir)?;
        sync_directory(&self.primary_root)
    }

    pub(super) fn ensure_marker_dir(&self) -> io::Result<()> {
        super::super::ensure_real_directory(&self.marker_dir)?;
        let canonical = self.marker_dir.canonicalize()?;
        if canonical != self.marker_dir || !canonical.starts_with(&self.runtime_dir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "artifact-use marker directory is not a real child of the runtime directory: {}",
                    self.marker_dir.display()
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn ensure_marker_dir_for_producer(&self, lock_preexisted: bool) -> io::Result<()> {
        match fs::symlink_metadata(&self.marker_dir) {
            Ok(metadata) if metadata.file_type().is_dir() => self.ensure_marker_dir(),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact-use marker path is not a real directory",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !lock_preexisted => {
                self.ensure_marker_dir()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact-use marker directory is missing for an existing lock; retain the checkout",
            )),
            Err(error) => Err(error),
        }
    }
}
