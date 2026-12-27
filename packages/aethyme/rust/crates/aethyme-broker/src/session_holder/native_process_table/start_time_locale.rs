//! Formatting a start time as `ps` prints it.

use super::*;

impl StartTimeLocale {
    pub(super) fn from_environment() -> Self {
        // SAFETY: both names are NUL-terminated; a null base asks for a
        // new locale object, which `Drop` frees.
        let mut locale =
            unsafe { libc::newlocale(libc::LC_ALL_MASK, c"".as_ptr(), std::ptr::null_mut()) };
        if locale.is_null() {
            // `ps` keeps the C locale when the environment names an
            // unusable one.
            // SAFETY: as above.
            locale =
                unsafe { libc::newlocale(libc::LC_ALL_MASK, c"C".as_ptr(), std::ptr::null_mut()) };
        }
        Self { locale }
    }

    pub(super) fn format(&self, start_seconds: u64) -> Option<String> {
        if self.locale.is_null() {
            return None;
        }
        let seconds = libc::time_t::try_from(start_seconds).ok()?;
        // SAFETY: plain old data; `localtime_r` fills it before it is read.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers reference live, correctly aligned values.
        if unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
            return None;
        }
        let mut buffer = [0 as libc::c_char; 128];
        // SAFETY: the buffer, format and `tm` are live for the call, the
        // format is NUL-terminated, and `self.locale` is a valid locale.
        let written = unsafe {
            libc::strftime_l(
                buffer.as_mut_ptr(),
                buffer.len(),
                c"%c".as_ptr(),
                &tm,
                self.locale,
            )
        };
        if written == 0 {
            return None;
        }
        let bytes = buffer[..written]
            .iter()
            .map(|byte| *byte as u8)
            .collect::<Vec<u8>>();
        // `ProcessTable::parse` rejoins `ps` fields with single spaces.
        Some(
            String::from_utf8_lossy(&bytes)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        )
    }
}

impl Drop for StartTimeLocale {
    fn drop(&mut self) {
        if !self.locale.is_null() {
            // SAFETY: the locale came from `newlocale` and is freed once.
            unsafe {
                libc::freelocale(self.locale);
            }
        }
    }
}
