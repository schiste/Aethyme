//! The prune log handle.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) const CACHE_PRUNE_TAIL_WINDOW_BYTES: u64 = 256 * 1024;

#[derive(Debug)]
pub(crate) struct CachePruneLog {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) cache_fd: OwnedFd,
    pub(super) environment_root: PathBuf,
    pub(super) cache_identity: CacheFsIdentity,
    pub(super) cache_path: PathBuf,
    pub(super) cap: u64,
}

impl CachePruneLog {
    pub(crate) fn append(&mut self, _text: &str) -> io::Result<()> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            validate_cache_root_path(
                &self.environment_root,
                &self.cache_path,
                self.cache_identity,
            )
            .map_err(cache_io_error)?;
            append_prune_log(
                self.cache_fd.as_raw_fd(),
                &self.environment_root,
                &self.cache_path,
                self.cache_identity,
                self.cap,
                _text,
            )
            .map_err(cache_io_error)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "safe environment-cache logs are supported only on macOS and Linux",
            ))
        }
    }

    pub(crate) fn tail(&mut self, _lines: usize) -> io::Result<Vec<String>> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            validate_cache_root_path(
                &self.environment_root,
                &self.cache_path,
                self.cache_identity,
            )
            .map_err(cache_io_error)?;
            tail_prune_log(
                self.cache_fd.as_raw_fd(),
                &self.environment_root,
                &self.cache_path,
                self.cache_identity,
                _lines,
            )
            .map_err(cache_io_error)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "safe environment-cache logs are supported only on macOS and Linux",
            ))
        }
    }
}
