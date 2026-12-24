//! The per-host key secret and HMAC-SHA256.
//!
//! Keys must change when a server would receive different credentials, but
//! nothing derived from a credential may be guessable from what `aethyme mcp`
//! prints or records: a plain SHA-256 of a short token or of an env file can
//! be brute-forced. Every value-derived part of a key is therefore an HMAC
//! under a random secret kept in `<host state>/mcp/key-secret` (mode 0600,
//! created on first use).

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

mod hmac;

pub use hmac::{hmac_hex, hmac_sha256};

pub const SECRET_FILE: &str = "key-secret";
const SECRET_BYTES: usize = 32;

/// The host's key secret, created when missing.
///
/// Creation writes a complete temporary file and hard-links it into place,
/// which never overwrites: a racing process that loses reads the winner's
/// secret, and a crash leaves either no secret or a whole one. A short or
/// unreadable secret is an error the caller must report, never replaced
/// silently.
pub fn load_or_create(directory: &Path) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let path = directory.join(SECRET_FILE);
    match read_valid(&path) {
        Ok(secret) => return Ok(secret),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let secret = random_bytes()?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".key-secret-")
        .tempfile_in(directory)?;
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    temporary.write_all(&secret)?;
    temporary.as_file().sync_all()?;
    match std::fs::hard_link(temporary.path(), &path) {
        Ok(()) => Ok(secret),
        // Another process created it first: use theirs.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_valid(&path),
        Err(error) => Err(error),
    }
    // `temporary` is removed when dropped; the link keeps the secret.
}

fn read_valid(path: &Path) -> std::io::Result<Vec<u8>> {
    let bytes = std::fs::read(path)?;
    if bytes.len() != SECRET_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} holds {} bytes, not {SECRET_BYTES}; remove it to create a new one",
                path.display(),
                bytes.len()
            ),
        ));
    }
    Ok(bytes)
}

/// Random bytes from the operating system.
pub fn random_bytes() -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; SECRET_BYTES];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}
