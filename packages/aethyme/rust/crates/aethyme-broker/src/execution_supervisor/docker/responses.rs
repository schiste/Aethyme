//! Accepting responses and identifying the executable.

use super::*;

pub(super) fn ok(cli: &Connection, args: &[String]) -> Result<String, SupervisorError> {
    let r = call(cli, args, RESPONSE_LIMIT, CONTROL_TIMEOUT)?;
    if !r.status.success() {
        return Err(SupervisorError::Infrastructure(format!(
            "Docker operation failed: {}",
            r.error
        )));
    }
    String::from_utf8(std::fs::read(r.file.path())?)
        .map(|s| s.trim().to_string())
        .map_err(|_| SupervisorError::Infrastructure("non-UTF-8 Docker response".into()))
}

pub(super) fn json(
    cli: &Connection,
    args: &[String],
) -> Result<serde_json::Value, SupervisorError> {
    Ok(serde_json::from_str(&ok(cli, args)?)?)
}

pub(super) fn executable_digest(path: &Path) -> Result<String, SupervisorError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = [0u8; 65536];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hash.update(&chunk[..n]);
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}
