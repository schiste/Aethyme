use super::*;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) mod content;

impl Broker {
    fn media_directory(&self, visibility: Visibility, create: bool) -> io::Result<PathBuf> {
        let state = self
            .storage_context()
            .host_state_dir
            .as_ref()
            .ok_or_else(|| io::Error::other("host state unavailable"))?;
        let common = self
            .repo_handle()
            .git_common_dir()
            .map_err(io::Error::other)?;
        let repo = crate::host_state::repository_key(self.main_root(), Some(&common));
        let mut root = state.canonicalize()?;
        if root
            .ancestors()
            .any(|ancestor| ancestor.join(".git").exists())
        {
            return Err(io::Error::other("media must remain outside Git"));
        }
        for part in [
            "knowledge-media-v1".to_string(),
            repo,
            format!("{visibility:?}"),
        ] {
            root.push(part);
            if create && !root.try_exists()? {
                match fs::create_dir(&root) {
                    Ok(()) => crate::host_state::protect_host_state_path(&root, true)?,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            if !fs::symlink_metadata(&root)?.is_dir() {
                return Err(io::Error::other("invalid media directory"));
            }
        }
        Ok(root)
    }

    pub fn attach_media(
        &self,
        session: i64,
        expected: u64,
        kind: MediaKind,
        summary: String,
        policy: &Access,
        source: impl Read,
    ) -> io::Result<Artifact> {
        let _span = crate::phase_telemetry::span("initiative_attach");
        let previous = self
            .initiative(session, policy.clearance)?
            .ok_or_else(|| io::Error::other("unregistered initiative"))?;
        if previous.revision != expected
            || previous.status != Status::Active
            || policy.offline
            || (previous.retention == Retention::Durable && !policy.approved_durable)
            || summary.trim().is_empty()
            || summary.len() > 2048
            || policy.max_bytes == 0
            || self
                .store_ref()
                .session(session)
                .map_err(io::Error::other)?
                .status
                .is_closed()
        {
            return Err(io::Error::other("attachment not authorized"));
        }
        let scratch = self
            .ensure_session_scratch(session)
            .path
            .ok_or_else(|| io::Error::other("no verified scratch"))?;
        let dir = self.media_directory(previous.visibility, true)?;
        let (sha256, bytes) = content::put(&scratch, &dir, source, policy.max_bytes)?;
        let artifact = Artifact {
            sha256,
            bytes,
            kind,
            summary,
            visibility: previous.visibility,
            retention: previous.retention,
        };
        if !previous.artifacts.contains(&artifact) {
            let mut next = previous.clone();
            next.artifacts.push(artifact.clone());
            next.revision = expected
                .checked_add(1)
                .ok_or_else(|| io::Error::other("revision overflow"))?;
            self.persist_initiative(Some(&previous), &next)?;
        }
        Ok(artifact)
    }

    pub fn read_media(&self, session: i64, digest: &str, policy: &Access) -> io::Result<Vec<u8>> {
        let _span = crate::phase_telemetry::span("initiative_read");
        let item = self
            .initiative(session, policy.clearance)?
            .ok_or_else(|| io::Error::other("unavailable"))?;
        let artifact = item
            .artifacts
            .iter()
            .find(|a| a.sha256 == digest)
            .ok_or_else(|| io::Error::other("unavailable"))?;
        let dir = self.media_directory(artifact.visibility, false)?;
        content::read(&dir, artifact, policy.max_bytes)
    }
}
