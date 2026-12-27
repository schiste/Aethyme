//! The control home and repository id on macOS.

use super::*;

#[cfg(target_os = "macos")]
pub(crate) fn control_home() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for GC service control"))?;
    absolute_directory(&home)
}

#[cfg(target_os = "macos")]
pub(crate) fn uuid_for_current_repository() -> io::Result<String> {
    current_repository().map(|(_, uuid)| uuid)
}
