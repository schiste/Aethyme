//! Creating marker files without following links.

use super::*;

pub(super) fn create_marker_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    configure_nofollow(&mut options);
    let file = options.open(path)?;
    super::super::verify_named_lock_file(path, &file)?;
    Ok(file)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn open_existing_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    configure_nofollow(&mut options);
    options.open(path)
}

pub(super) fn configure_nofollow(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open a reparse point itself; metadata verification rejects it.
        options.custom_flags(0x0020_0000);
    }
}

pub(super) fn write_new_marker(
    path: &Path,
    file: &File,
    marker: &ArtifactUseMarker,
    marker_dir: &Path,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(marker)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact-use marker exceeds its bounded record size",
        ));
    }
    let mut file = file;
    file.write_all(&bytes)?;
    file.sync_all()?;
    super::super::verify_named_lock_file(path, file)?;
    sync_directory(marker_dir)
}
