//! The identifier of the current boot.

#[cfg(test)]
use super::*;

/// An identifier unique to the current boot (`kern.bootsessionuuid` on
/// macOS, `/proc/sys/kernel/random/boot_id` on Linux), or `None` when the
/// platform cannot say. Unlike the boot time it does not move with the
/// clock. Read once per process.
pub(crate) fn boot_id() -> Option<String> {
    #[cfg(test)]
    {
        let _native_reader: fn() -> Option<String> = read_boot_id;
        TEST_BOOT_ID.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        static BOOT_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        BOOT_ID.get_or_init(read_boot_id).clone()
    }
}

#[cfg(target_os = "macos")]
fn read_boot_id() -> Option<String> {
    let name = c"kern.bootsessionuuid";
    let mut buffer = [0u8; 128];
    let mut length = buffer.len();
    // SAFETY: the name is NUL-terminated; `buffer` and `length` describe
    // writable storage of `length` bytes; no new value is supplied.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let text = buffer.get(..length)?;
    let text = text.split(|byte| *byte == 0).next()?;
    let id = std::str::from_utf8(text).ok()?.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

#[cfg(target_os = "linux")]
fn read_boot_id() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_boot_id() -> Option<String> {
    None
}
