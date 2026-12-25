//! Making the captured storage paths absolute.

use super::*;

impl BrokerStorageContext {
    pub(super) fn anchor_relative_paths(&mut self) -> Result<(), String> {
        let needs_current_directory = self
            .host_state_dir
            .as_deref()
            .is_some_and(|path| !path.is_absolute())
            || self
                .host_resource_db_path
                .as_deref()
                .is_some_and(|path| !path.is_absolute())
            || self
                .host_cache_dir
                .as_deref()
                .is_some_and(|path| !path.is_absolute())
            || self
                .host_operation_db_path
                .as_deref()
                .is_some_and(|path| !path.is_absolute())
            || self
                .worktree_root_override
                .as_deref()
                .is_some_and(|path| !path.is_absolute())
            || self
                .worktree_root_environment_override
                .as_deref()
                .is_some_and(|path| !path.is_absolute())
            || self
                .collaboration_state_dir
                .as_deref()
                .is_some_and(|path| !path.is_absolute());
        if !needs_current_directory {
            return Ok(());
        }
        let current_directory = std::env::current_dir().map_err(|error| {
            format!("cannot anchor relative storage paths to the parent current directory: {error}")
        })?;
        for path in [
            &mut self.host_state_dir,
            &mut self.host_resource_db_path,
            &mut self.host_cache_dir,
            &mut self.host_operation_db_path,
            &mut self.worktree_root_override,
            &mut self.worktree_root_environment_override,
            &mut self.collaboration_state_dir,
        ] {
            if let Some(path) = path
                && !path.is_absolute()
            {
                *path = current_directory.join(&*path);
            }
        }
        Ok(())
    }

    pub(super) fn ensure_absolute_paths(&self) -> Result<(), String> {
        let repository_root = self
            .repository_root
            .as_deref()
            .ok_or_else(|| "child context has no repository root binding".to_string())?;
        if !repository_root.is_absolute() {
            return Err("child context repository root must be absolute".into());
        }
        let git_common_dir = self
            .git_common_dir
            .as_deref()
            .ok_or_else(|| "child context has no Git common-directory binding".to_string())?;
        if !git_common_dir.is_absolute() {
            return Err("child context Git common directory must be absolute".into());
        }
        for (name, path) in [
            ("host state directory", self.host_state_dir.as_deref()),
            (
                "host resource database",
                self.host_resource_db_path.as_deref(),
            ),
            ("host cache directory", self.host_cache_dir.as_deref()),
            (
                "host-operation database",
                self.host_operation_db_path.as_deref(),
            ),
            (
                "exact worktree root",
                self.worktree_root_override.as_deref(),
            ),
            (
                "worktree-root container",
                self.worktree_root_environment_override.as_deref(),
            ),
            (
                "collaboration state directory",
                self.collaboration_state_dir.as_deref(),
            ),
            (
                "preparation-cache root override",
                self.preparation_cache_root_override.as_deref(),
            ),
        ] {
            if let Some(path) = path
                && !path.is_absolute()
            {
                return Err(format!("child context {name} must be absolute"));
            }
        }
        Ok(())
    }

    pub(super) fn anchor_override_path(&mut self, label: &str, path: PathBuf) -> PathBuf {
        if path.is_absolute() {
            return path;
        }
        match std::env::current_dir() {
            Ok(current_directory) => current_directory.join(path),
            Err(error) => {
                self.capture_error.get_or_insert_with(|| {
                    format!(
                        "cannot anchor relative {label} to the broker current directory: {error}"
                    )
                });
                path
            }
        }
    }
}
