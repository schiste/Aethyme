//! Opening and identifying the serving pointer file.

use super::{ServingFileIdentity, io};
use std::fs::File;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::Path;

#[cfg(unix)]
pub(super) fn open_serving_pointer(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
pub(super) fn open_serving_pointer(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(unix)]
pub(super) fn serving_file_identity(
    metadata: &std::fs::Metadata,
) -> io::Result<ServingFileIdentity> {
    use std::os::unix::fs::MetadataExt;

    Ok(ServingFileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(not(unix))]
pub(super) fn serving_file_identity(
    _metadata: &std::fs::Metadata,
) -> io::Result<ServingFileIdentity> {
    Ok(ServingFileIdentity)
}
