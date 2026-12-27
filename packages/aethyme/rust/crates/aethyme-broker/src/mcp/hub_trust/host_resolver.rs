use super::*;

impl HostResolver {
    pub fn from_environment() -> Self {
        Self::new(
            crate::host_state::default_host_state_dir(),
            std::env::vars_os().collect(),
            crate::service::transport::owner(),
        )
    }

    pub fn new(
        state_dir: Option<PathBuf>,
        environment: Vec<(OsString, OsString)>,
        uid: u32,
    ) -> Self {
        Self {
            state_dir,
            environment,
            uid,
        }
    }

    pub(super) fn variable(&self, name: &str) -> Option<&OsString> {
        self.environment
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// The directory and files the trust decision rests on must belong to
    /// the hub's user and not be writable by anyone else.
    pub(super) fn check_trusted_state(&self, mcp_dir: &Path) -> Result<(), Refusal> {
        for (path, kind) in [
            (mcp_dir.to_path_buf(), Kind::Directory),
            (mcp_dir.join("services.toml"), Kind::File),
            (mcp_dir.join(trust::TRUST_FILE), Kind::File),
        ] {
            private_to_owner(&path, kind, self.uid)
                .map_err(|detail| refuse("trust_store_unsafe", detail))?;
        }
        Ok(())
    }
}
