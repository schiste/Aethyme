//! File access that does not follow a symlink in the last path component.
//! The repository being read is untrusted, so a link planted in it must not
//! redirect a write to a file outside it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

/// Opens `target`, failing on Unix if it is a symlink at that moment.
fn open(target: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(options, libc::O_NOFOLLOW);
    options.open(target)
}

pub(crate) fn read(target: &Path) -> io::Result<String> {
    let mut content = String::new();
    open(target, OpenOptions::new().read(true))?.read_to_string(&mut content)?;
    Ok(content)
}

pub(crate) fn write(target: &Path, content: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    open(target, &mut options)?.write_all(content.as_bytes())
}

/// Writes a report whose name the caller did not choose, saying why when a
/// symlink already has that name.
pub(crate) fn write_default_report(target: &Path, content: &str) -> io::Result<()> {
    if fs::symlink_metadata(target).is_ok_and(|meta| meta.is_symlink()) {
        return Err(io::Error::other(format!(
            "{} is a symbolic link; remove it or choose a path with --output",
            target.display()
        )));
    }
    write(target, content)
}
