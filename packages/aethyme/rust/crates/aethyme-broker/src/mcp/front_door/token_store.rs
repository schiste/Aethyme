use super::*;

/// The host token file.
#[derive(Debug, Clone)]
pub struct TokenStore {
    pub(super) path: PathBuf,
}

impl TokenStore {
    /// The token file inside `mcp_directory` (`<host state>/mcp`).
    pub fn new(mcp_directory: &Path) -> Self {
        Self {
            path: mcp_directory.join(TOKEN_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The token. A file that is not a regular file of this user, mode
    /// `0600`, holding exactly 64 hex digits is refused, never repaired.
    pub fn read(&self) -> io::Result<String> {
        let metadata = std::fs::symlink_metadata(&self.path)?;
        if !metadata.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the front-door token is not a regular file",
            ));
        }
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the front-door token file is readable by others; run `aethyme mcp front-door token rotate`",
            ));
        }
        if metadata.uid() != crate::service::transport::owner() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the front-door token file belongs to another user",
            ));
        }
        let text = std::fs::read_to_string(&self.path)?;
        let token = text.trim();
        let valid = token.len() == TOKEN_HEX_LEN
            && token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the front-door token file does not hold 64 hex digits; run `aethyme mcp front-door token rotate`",
            ));
        }
        Ok(token.to_string())
    }
}
