//! Random marker values.

use super::*;

pub(super) fn random_hex(path: &Path, length: usize) -> Result<String, BrokerError> {
    let bytes = random_bytes(path, length)?;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(output, "{byte:02x}")
            .map_err(|_| refusal("could not encode repository UUID temporary nonce"))?;
    }
    Ok(output)
}

pub(super) fn random_bytes(path: &Path, length: usize) -> Result<Vec<u8>, BrokerError> {
    let mut bytes = vec![0; length];
    let mut random = File::open("/dev/urandom").map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    random
        .read_exact(&mut bytes)
        .map_err(|source| BrokerError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(bytes)
}
