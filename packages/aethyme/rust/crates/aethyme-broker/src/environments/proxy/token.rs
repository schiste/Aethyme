//! The proxy port and token.

use super::{DEFAULT_PROXY_PORT, PROXY_PORT_ENV, TOKEN_FILE};
use std::io::{self, Read, Write};
use std::path::Path;

pub fn proxy_port() -> u16 {
    std::env::var(PROXY_PORT_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_PROXY_PORT)
}

/// Read the wake token, creating it (owner-only) on first use.
pub fn ensure_token(root: &Path) -> io::Result<String> {
    let path = root.join(TOKEN_FILE);
    if let Ok(token) = std::fs::read_to_string(&path)
        && token.trim().len() == 64
    {
        return Ok(token.trim().to_string());
    }
    std::fs::create_dir_all(root)?;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(token.as_bytes())?;
    temporary.persist(&path).map_err(|error| error.error)?;
    crate::host_state::protect_host_state_path(&path, false)?;
    Ok(token)
}
