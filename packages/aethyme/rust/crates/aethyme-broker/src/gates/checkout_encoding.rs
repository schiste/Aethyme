//! Encoding a checkout in a pid record.

use super::*;

/// A checkout path as one whitespace-free token: lowercase hex of its bytes.
/// Checkout paths may contain spaces, and both the pidfile and the owner-lock
/// holder line are split on whitespace by older readers.
pub(crate) fn encode_gate_checkout(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().as_bytes().to_vec();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The absolute path [`encode_gate_checkout`] wrote, or `None` for anything
/// else (`-`, odd length, non-hex, a relative path).
pub(crate) fn decode_gate_checkout(token: &str) -> Option<PathBuf> {
    if token.is_empty()
        || !token.len().is_multiple_of(2)
        || !token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(token.len() / 2);
    for pair in token.as_bytes().chunks(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(String::from_utf8(bytes).ok()?);
    path.is_absolute().then_some(path)
}
