//! Platform differences of stat fields.

use super::*;

#[cfg(target_os = "linux")]
pub(super) fn intent_stat_mode(stat: &libc::stat) -> u32 {
    stat.st_mode
}

#[cfg(target_os = "macos")]
pub(super) fn intent_stat_mode(stat: &libc::stat) -> u32 {
    u32::from(stat.st_mode)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn intent_stat_device(stat: &libc::stat) -> Result<u64, String> {
    #[cfg(target_os = "linux")]
    let device = stat.st_dev;
    #[cfg(target_os = "macos")]
    let device = u64::try_from(stat.st_dev)
        .map_err(|_| "archive cleanup intent has an invalid device id".to_owned())?;
    Ok(device)
}
