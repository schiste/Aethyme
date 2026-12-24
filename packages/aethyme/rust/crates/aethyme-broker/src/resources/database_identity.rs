//! Recognising the database file behind a path.

use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HostResourceDatabaseIdentity {
    /// Absolute path supplied by the caller, captured before SQLite opens it.
    pub(super) requested_path: PathBuf,
    pub(super) canonical_path: PathBuf,
    #[cfg(unix)]
    pub(super) device: u64,
    #[cfg(unix)]
    pub(super) inode: u64,
}

impl HostResourceDatabaseIdentity {
    pub(super) fn absolute_path(path: &Path) -> Result<PathBuf, HostResourceError> {
        if path.is_absolute() {
            Ok(path.to_path_buf())
        } else {
            Ok(std::env::current_dir()
                .map_err(|source| HostResourceError::Io {
                    path: PathBuf::from("."),
                    source,
                })?
                .join(path))
        }
    }

    pub(super) fn capture_if_present(path: &Path) -> Result<Option<Self>, HostResourceError> {
        match Self::capture(path) {
            Ok(identity) => Ok(Some(identity)),
            Err(HostResourceError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn capture(path: &Path) -> Result<Self, HostResourceError> {
        let requested_path = Self::absolute_path(path)?;
        let canonical_path =
            requested_path
                .canonicalize()
                .map_err(|source| HostResourceError::Io {
                    path: requested_path.clone(),
                    source,
                })?;
        let metadata =
            std::fs::metadata(&canonical_path).map_err(|source| HostResourceError::Io {
                path: canonical_path.clone(),
                source,
            })?;
        if !metadata.is_file() {
            return Err(HostResourceError::InvalidRequest(
                "host resource database path is not a regular file".into(),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Ok(Self {
                requested_path,
                canonical_path,
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            // Other targets are bound to the canonical path only; this does
            // not claim to detect replacement at the same path.
            Ok(Self {
                requested_path,
                canonical_path,
            })
        }
    }

    pub(super) fn ensure_current_path_identity(&self) -> Result<(), HostResourceError> {
        let current = Self::capture(&self.requested_path)?;
        if current != *self {
            return Err(HostResourceError::InvalidRequest(
                "host resource database path no longer identifies the database opened for managed-storage activation".into(),
            ));
        }
        Ok(())
    }
}
