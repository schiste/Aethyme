//! Which object on disk a path or metadata names.

use super::*;

pub(super) fn metadata_identity(
    #[cfg(any(unix, windows))] metadata: &fs::Metadata,
    #[cfg(not(any(unix, windows)))] _metadata: &fs::Metadata,
) -> io::Result<DirectoryIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirectoryIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let device = metadata.volume_serial_number().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use volume identity is unavailable",
            )
        })?;
        let inode = metadata.file_index().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use file identity is unavailable",
            )
        })?;
        Ok(DirectoryIdentity {
            device: u64::from(device),
            inode,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use file identity is unavailable",
        ))
    }
}

pub(super) fn invalid_marker(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub(super) fn directory_identity(path: &Path) -> io::Result<DirectoryIdentity> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("artifact-use root is not a directory: {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(DirectoryIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let device = metadata.volume_serial_number().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use root volume identity is unavailable",
            )
        })?;
        let inode = metadata.file_index().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "artifact-use root file identity is unavailable",
            )
        })?;
        Ok(DirectoryIdentity {
            device: u64::from(device),
            inode,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use root identity is unavailable on this platform",
        ))
    }
}
