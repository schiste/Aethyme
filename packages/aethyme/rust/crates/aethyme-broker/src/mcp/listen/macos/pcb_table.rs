use super::*;

/// The `net.inet.tcp.pcblist_n` table, grown until it fits.
pub(super) fn read_pcblist() -> Result<Vec<u8>, String> {
    let name = c"net.inet.tcp.pcblist_n";
    let mut size: libc::size_t = 0;
    // SAFETY: a null buffer asks only for the size; `size` is valid.
    let asked = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if asked != 0 {
        return Err("pcblist_unreadable".into());
    }
    for _ in 0..4 {
        // The table can grow between the two calls.
        let mut table = vec![0_u8; size + size / 4 + 4096];
        let mut length: libc::size_t = table.len();
        // SAFETY: `table` is writable for `length` bytes.
        let read = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                table.as_mut_ptr().cast(),
                &raw mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        if read == 0 {
            table.truncate(length);
            return Ok(table);
        }
        size = size.saturating_mul(2).max(65_536);
    }
    Err("pcblist_unreadable".into())
}
