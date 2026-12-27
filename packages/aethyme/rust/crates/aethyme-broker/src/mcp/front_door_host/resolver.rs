use super::*;

// ---------------------------------------------------------------------------
// The resolver

/// Serves the host file's shared entries.
pub struct HostResolver {
    /// `<host state>/mcp`.
    pub(super) mcp_directory: PathBuf,
}

impl HostResolver {
    pub fn new(mcp_directory: &Path) -> Self {
        Self {
            mcp_directory: mcp_directory.to_path_buf(),
        }
    }

    pub(super) fn load(&self) -> config::Loaded {
        config::load(
            &Sources {
                host_file: Some(self.mcp_directory.join("services.toml")),
                repository: None,
                trusted_digests: Vec::new(),
            },
            &GitCheckouts,
            None,
        )
    }
}
