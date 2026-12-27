//! Cloning one file.

use super::*;

#[cfg(target_os = "macos")]
pub(crate) fn clone_file(source: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let source = CString::new(source.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let destination = CString::new(destination.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both arguments are valid NUL-terminated strings that outlive
    // the call; clonefile(2) only reads them.
    if unsafe { libc::clonefile(source.as_ptr(), destination.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn clone_file(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    /// `FICLONE`, `_IOW(0x94, 9, int)`, spelled out so glibc and musl (whose
    /// `ioctl` request types differ) build the same call.
    const FICLONE: u32 = 0x4004_9409;
    let source_file = fs::File::open(source)?;
    let destination_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    // SAFETY: both descriptors stay open for the duration of the call, and
    // FICLONE takes the source descriptor by value.
    let result = unsafe {
        libc::ioctl(
            destination_file.as_raw_fd(),
            FICLONE as _,
            source_file.as_raw_fd(),
        )
    };
    if result == 0 {
        Ok(())
    } else {
        let error = io::Error::last_os_error();
        drop(destination_file);
        remove_probe_file(destination);
        Err(error)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn clone_file(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no copy-on-write clone primitive on this platform",
    ))
}
