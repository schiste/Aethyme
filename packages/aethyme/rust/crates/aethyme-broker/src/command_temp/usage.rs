//! Pointing a command at its run directory.

use super::*;

impl CommandTemp {
    /// The run directory itself.
    pub(crate) fn run_dir(&self) -> PathBuf {
        self.scratch.join(LIVE_CONTAINER).join(&self.name)
    }

    /// The path the command's temp variables name: the alias when the run
    /// directory's own path is too long for sockets.
    pub(crate) fn tmpdir(&self) -> PathBuf {
        self.alias.clone().unwrap_or_else(|| self.run_dir())
    }

    /// The variables to set on the command.
    pub(crate) fn environment(&self) -> Vec<(String, String)> {
        let tmpdir = self.tmpdir().to_string_lossy().into_owned();
        TEMP_VARIABLES
            .iter()
            .chain(std::iter::once(&COMMAND_TEMP_ENV))
            .map(|key| ((*key).to_owned(), tmpdir.clone()))
            .collect()
    }

    /// Set the variables on `command`.
    pub(crate) fn apply(&self, command: &mut std::process::Command) {
        for (key, value) in self.environment() {
            command.env(key, value);
        }
    }
}
