//! Where the lane's files live, from the process environment.

use super::*;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

impl Environment {
    pub fn from_process() -> Option<Self> {
        let host_dir = crate::host_state::default_host_state_dir()?.join(HOST_DIRECTORY);
        Some(Self {
            host_dir,
            home: env_path("HOME"),
            codex_home: env_path("CODEX_HOME"),
            claude_home: env_path("CLAUDE_CONFIG_DIR"),
            use_registry: true,
            free_space_override: None,
        })
    }

    /// The directories the enabled providers resolve to.
    pub fn layout(&self, config: &TranscriptsConfig) -> providers::Layout {
        let resolve = |provider: Provider,
                       configured: &Option<PathBuf>,
                       from_env: &Option<PathBuf>,
                       default: &str| {
            config
                .providers
                .contains(&provider)
                .then(|| {
                    configured
                        .clone()
                        .or_else(|| from_env.clone())
                        .or_else(|| self.home.as_ref().map(|home| home.join(default)))
                })
                .flatten()
        };
        providers::Layout {
            codex_home: resolve(
                Provider::Codex,
                &config.codex_home,
                &self.codex_home,
                ".codex",
            ),
            claude_home: resolve(
                Provider::Claude,
                &config.claude_home,
                &self.claude_home,
                ".claude",
            ),
            host_dir: self.host_dir.clone(),
        }
    }
}

/// This host's environment and transcript settings, read once per process.
/// `None` when the host state cannot be resolved or the settings cannot be
/// read (then nothing runs).
pub(crate) fn host_settings() -> Option<&'static (Environment, TranscriptsConfig)> {
    HOST_SETTINGS
        .get_or_init(|| {
            let environment = Environment::from_process()?;
            let config = TranscriptsConfig::load(&environment.host_dir).ok()?;
            Some((environment, config))
        })
        .as_ref()
}
