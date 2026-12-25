//! A process's command line from `KERN_PROCARGS2`.

use super::*;

/// The command line of `pid` from `KERN_PROCARGS2`, its argument words
/// joined by single spaces as `ProcessTable::parse` reads `ps` output.
pub(in super::super) fn args(pid: i64) -> Option<String> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut argmax: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `name` holds two MIB entries, and `argmax`/`size` describe
    // writable storage of the size `KERN_ARGMAX` returns.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            2,
            (&mut argmax as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || argmax <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; argmax as usize];
    let mut size = buffer.len();
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: `name` holds three MIB entries and `buffer` owns `size`
    // writable bytes; the kernel updates `size` to the bytes written.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    parse_procargs2(buffer.get(..size)?)
}

/// `KERN_PROCARGS2`: a native-endian `argc`, the executable path, NUL
/// padding, then `argc` NUL-terminated arguments (then the environment,
/// which is never read).
pub(in super::super) fn parse_procargs2(buffer: &[u8]) -> Option<String> {
    let argc_bytes = buffer.get(..std::mem::size_of::<libc::c_int>())?;
    let argc = libc::c_int::from_ne_bytes(argc_bytes.try_into().ok()?);
    let argc = usize::try_from(argc).ok().filter(|argc| *argc > 0)?;
    let rest = &buffer[std::mem::size_of::<libc::c_int>()..];
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let mut cursor = path_end;
    while rest.get(cursor) == Some(&0) {
        cursor += 1;
    }
    let mut words = Vec::new();
    for argument in rest.get(cursor..)?.split(|byte| *byte == 0).take(argc) {
        words.extend(
            String::from_utf8_lossy(argument)
                .split_whitespace()
                .map(str::to_owned),
        );
    }
    (!words.is_empty()).then(|| words.join(" "))
}
