//! The spec and snapshot of a shared environment.

use super::{EXPORT_MARKER, export_for, home, io};
use crate::environments::compile::{
    CompileContext, CompiledEnvironment, EnvironmentOwner, compile,
};
use crate::environments::lifecycle::{Lifecycle, LifecycleError, export_commit};
use crate::environments::spec::{EnvironmentsFile, HostEnvironmentsFile, SharedSpec};
use crate::environments::{ENVIRONMENTS_FILE, parse_loaded};
use std::io::{self};
use std::path::{Path, PathBuf};

impl Lifecycle {
    pub(super) fn shared_spec(
        file: &EnvironmentsFile,
        name: &str,
    ) -> Result<SharedSpec, LifecycleError> {
        file.shared
            .iter()
            .find(|s| s.name == name)
            .cloned()
            .ok_or_else(|| io(format!("no [[shared]] environment named {name:?}")))
    }

    /// Export `sha` (once) and compile the shared profile from the file as
    /// committed at that revision.
    pub(super) fn shared_snapshot(
        &self,
        main_root: &Path,
        repository: &str,
        name: &str,
        sha: &str,
        host: &HostEnvironmentsFile,
        owner: &str,
    ) -> Result<(CompiledEnvironment, PathBuf), LifecycleError> {
        let export = export_for(&self.root, repository, name, sha);
        // Complete only once the marker is in place: export into a staging
        // directory and rename, so an interrupted export is never reused.
        if !export.join(EXPORT_MARKER).is_file() {
            let staging = export.with_extension("staging");
            for stale in [&staging, &export] {
                if stale.exists() {
                    std::fs::remove_dir_all(stale).map_err(io)?;
                }
            }
            std::fs::create_dir_all(&staging).map_err(io)?;
            export_commit(main_root, sha, &staging).map_err(io)?;
            std::fs::write(staging.join(EXPORT_MARKER), sha).map_err(io)?;
            std::fs::rename(&staging, &export).map_err(io)?;
        }
        let text = std::fs::read_to_string(export.join(ENVIRONMENTS_FILE)).map_err(io)?;
        let file = parse_loaded::<EnvironmentsFile>(
            export.join(ENVIRONMENTS_FILE),
            ENVIRONMENTS_FILE,
            &text,
        )
        .value
        .map_err(|diagnostic| io(diagnostic.render()))?;
        let spec = Self::shared_spec(&file, name)?;
        let fingerprint = crate::console::worktree_fingerprint(&home(&self.root, repository, name));
        let mut snapshot = compile(
            &file,
            host,
            &spec.profile,
            ENVIRONMENTS_FILE,
            &CompileContext {
                repository: repository.to_string(),
                owner: EnvironmentOwner::Ref {
                    name: owner.to_string(),
                },
                worktree_fingerprint: fingerprint,
                source_commit: Some(sha.to_string()),
                source_dirty: false,
                source_digest: String::new(),
            },
        )
        .map_err(io)?;
        // A shared environment runs without its optional components (E20).
        super::super::compile::select_components(&mut snapshot, &Default::default());
        if let Some(idle) = spec.idle_seconds {
            snapshot.idle_seconds = idle;
        }
        Ok((snapshot, export))
    }
}
