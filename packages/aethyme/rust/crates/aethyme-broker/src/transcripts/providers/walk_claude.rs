//! Walking the Claude transcript directories.

use super::*;

impl Walker<'_> {
    /// Claude Code: `projects/<project-dir>/<uuid>.jsonl`.
    pub(super) fn claude_projects(&mut self, projects_root: &Path, archive_root: &Path) {
        let Some(projects) = self.entries(projects_root, |_, is_dir| is_dir) else {
            return;
        };
        for (project, metadata) in projects {
            if !metadata.is_dir() {
                continue;
            }
            let Some(entries) = self.entries(&project, |name, _| {
                session_id_from_file_name(Provider::Claude, name).is_some()
            }) else {
                continue;
            };
            for (path, metadata) in entries {
                if !metadata.is_file() {
                    continue;
                }
                let named = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        session_id_from_file_name(Provider::Claude, name).is_some()
                    });
                if named
                    && let Some(destination) =
                        claude_destination(archive_root, projects_root, &path)
                {
                    self.push(Provider::Claude, path, &metadata, destination);
                }
            }
        }
    }

    /// Temporary files left in the Claude archive tree.
    pub(super) fn claude_archive_temps(&mut self, archive_root: &Path) {
        let Some(projects) = self.entries(archive_root, |name, is_dir| {
            is_dir || name.starts_with(TEMP_PREFIX)
        }) else {
            return;
        };
        for (project, metadata) in projects {
            if metadata.is_dir()
                && let Some(entries) =
                    self.entries(&project, |name, _| name.starts_with(TEMP_PREFIX))
            {
                for (path, metadata) in entries {
                    self.note_temp(&path, &metadata);
                }
            } else {
                self.note_temp(&project, &metadata);
            }
        }
    }
}
