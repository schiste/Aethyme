//! Proof of when this machine started.

use super::*;

pub(super) fn read_boot_proof() -> Result<BootProof, String> {
    let (source, boot_time) = read_os_boot_time()?;
    let safe_before = Timestamp {
        seconds: boot_time
            .seconds
            .checked_sub(SAFETY_MARGIN_SECONDS)
            .ok_or_else(|| "boot time is outside the supported timestamp range".to_string())?,
        nanoseconds: boot_time.nanoseconds,
    };
    Ok(BootProof {
        source,
        boot_time,
        safe_before,
        safety_margin_seconds: SAFETY_MARGIN_SECONDS,
    })
}

/// When the host booted, in whole Unix seconds, from the same native source
/// as the boot proof; `None` where it cannot be read.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn os_boot_unix_seconds() -> Option<i64> {
    read_os_boot_time().ok().map(|(_, boot)| boot.seconds)
}

/// The operating-system boot time in epoch milliseconds, from the same native
/// source this recovery proves its lock age against.
pub(crate) fn os_boot_time_ms() -> Option<i64> {
    let (_, boot) = read_os_boot_time().ok()?;
    boot.seconds
        .checked_mul(1_000)?
        .checked_add(i64::from(boot.nanoseconds / 1_000_000))
}
