use super::{Marker, marker_in};

/// `KERN_PROCARGS2` of `pid`: its argv and marker. `None` when the
/// kernel refuses (another user's process).
pub(super) fn read(pid: i64) -> Option<(Vec<String>, Option<Marker>)> {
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
    let mut buffer = vec![0u8; usize::try_from(argmax).ok()?];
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
    parse(buffer.get(..size)?)
}

/// A native-endian `argc`, the executable path, NUL padding, `argc`
/// NUL-terminated arguments, then the environment.
fn parse(buffer: &[u8]) -> Option<(Vec<String>, Option<Marker>)> {
    let width = std::mem::size_of::<libc::c_int>();
    let argc = libc::c_int::from_ne_bytes(buffer.get(..width)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok().filter(|argc| *argc > 0)?;
    let rest = &buffer[width..];
    let mut cursor = rest.iter().position(|byte| *byte == 0)?;
    while rest.get(cursor) == Some(&0) {
        cursor += 1;
    }
    let mut words = rest.get(cursor..)?.split(|byte| *byte == 0);
    let argv: Vec<String> = words
        .by_ref()
        .take(argc)
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect();
    let environment: Vec<u8> = words
        .take_while(|word| !word.is_empty())
        .flat_map(|word| word.iter().copied().chain(std::iter::once(0)))
        .collect();
    Some((argv, marker_in(&environment)))
}
