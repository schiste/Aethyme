//! The client side of the daemon socket.

use super::*;

/// Convenience client: send one JSON request to the daemon and read the
/// response line. Used by the CLI's `daemon status` and by tests.
pub fn send_request(socket: &Path, request: &serde_json::Value) -> Result<String, String> {
    let mut stream =
        UnixStream::connect(socket).map_err(|e| format!("connect {}: {}", socket.display(), e))?;
    let bytes = serde_json::to_vec(request).map_err(|e| format!("encode: {e}"))?;
    stream
        .write_all(&bytes)
        .map_err(|e| format!("write: {e}"))?;
    stream.write_all(b"\n").map_err(|e| format!("write: {e}"))?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| format!("shutdown write: {e}"))?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| format!("read: {e}"))?;
    Ok(response)
}
