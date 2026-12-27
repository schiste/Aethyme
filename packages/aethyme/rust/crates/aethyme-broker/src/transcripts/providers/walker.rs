//! Reading directory entries within the scan bound.

use super::*;

impl Walker<'_> {
    /// Entries of `directory` that `wanted(name, is_dir)` keeps, or `None`
    /// when it is absent or unreadable. The directory's own type field
    /// screens entries before any `lstat`: the Codex archive holds tens of
    /// thousands of compressed transcripts that can never be candidates, and
    /// stating each one stalled the pass for minutes whenever cleanup was
    /// deleting on the same disk.
    pub(super) fn entries(
        &mut self,
        directory: &Path,
        wanted: impl Fn(&str, bool) -> bool,
    ) -> Option<Vec<(PathBuf, fs::Metadata)>> {
        let reader = match fs::read_dir(directory) {
            Ok(reader) => reader,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => {
                self.scan.unreadable += 1;
                return None;
            }
        };
        let mut entries = Vec::new();
        for entry in reader {
            self.visited += 1;
            if self.visited > MAX_SCAN_ENTRIES {
                self.scan.truncated = true;
                break;
            }
            self.scan.entries_listed += 1;
            let Ok(entry) = entry else {
                self.scan.unreadable += 1;
                continue;
            };
            // A type the directory cannot report is stated below, as before.
            let is_dir = entry.file_type().map_or(true, |kind| kind.is_dir());
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|name| wanted(name, is_dir))
            {
                continue;
            }
            self.scan.entries_stated += 1;
            let path = entry.path();
            // Never follow a symbolic link: only real files are archived.
            match fs::symlink_metadata(&path) {
                Ok(metadata) => entries.push((path, metadata)),
                Err(_) => self.scan.unreadable += 1,
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Some(entries)
    }

    pub(super) fn push(
        &mut self,
        provider: Provider,
        path: PathBuf,
        metadata: &fs::Metadata,
        destination: PathBuf,
    ) {
        let agent_session_id = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| session_id_from_file_name(provider, name));
        self.scan.transcripts.push(Transcript {
            provider,
            agent_session_id,
            destination,
            bytes: metadata.len(),
            modified_ms: modified_ms(metadata),
            path,
        });
    }

    pub(super) fn note_temp(&mut self, path: &Path, metadata: &fs::Metadata) -> bool {
        let is_temp = metadata.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(TEMP_PREFIX));
        if is_temp {
            self.scan.leftover_temps.push(path.to_path_buf());
        }
        is_temp
    }
}
