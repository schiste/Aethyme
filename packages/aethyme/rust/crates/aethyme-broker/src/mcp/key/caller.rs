use super::*;

impl Caller {
    /// The current process's working directory and environment.
    pub fn current(from_worktree: bool) -> std::io::Result<Self> {
        let cwd = std::env::current_dir()?;
        let host = super::super::host_directory();
        let (key_secret, key_secret_error) = match host.as_deref() {
            Some(directory) => match secret::load_or_create(directory) {
                Ok(secret) => (secret, None),
                Err(error) => (
                    secret::random_bytes().unwrap_or_default(),
                    Some(error.to_string()),
                ),
            },
            None => (
                secret::random_bytes().unwrap_or_default(),
                Some("the host state directory cannot be resolved".to_string()),
            ),
        };
        Ok(Self {
            cwd,
            path_env: std::env::var_os("PATH"),
            npm_cache: super::super::resolve::npm_cache_dir(
                std::env::var_os("npm_config_cache").as_deref(),
                std::env::var_os("HOME").as_deref(),
            ),
            from_worktree,
            env: std::env::vars_os().collect(),
            key_secret,
            key_secret_error,
            identity_cache: host.map(|directory| directory.join(identity::CACHE_DIRECTORY)),
            limits: DEFAULT_LIMITS,
        })
    }

    pub(super) fn variable(&self, name: &str) -> Option<&OsString> {
        self.env
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
}

impl CopyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CopyKind::Stable => "stable",
            CopyKind::Worktree => "worktree",
        }
    }
}
