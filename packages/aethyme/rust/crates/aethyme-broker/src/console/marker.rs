//! The runtime marker and its digest.

use super::*;

impl ConsoleRuntimeMarker {
    pub fn for_grant(
        grant: &HostResourceGrant,
        repository: &str,
        worktree_root: &Path,
        mode: ConsoleMode,
        canonical: bool,
        parallel: bool,
        revision: &ConsoleRevision,
    ) -> io::Result<Self> {
        let port = console_port(&grant.lease)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "console lease has no port"))?
            .parse::<u16>()
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("console lease has an invalid port: {error}"),
                )
            })?;
        let worktree = worktree_root
            .canonicalize()
            .unwrap_or_else(|_| worktree_root.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let mut marker = Self {
            schema_version: CONSOLE_MARKER_SCHEMA_VERSION,
            marker_digest: String::new(),
            request_id: grant.lease.request_id.clone(),
            lease_id: grant.lease.lease_id.clone(),
            repository: repository.into(),
            branch: revision.branch.clone(),
            commit: revision.commit.clone(),
            dirty: revision.dirty,
            worktree,
            worktree_fingerprint: grant.lease.worktree_fingerprint.clone(),
            port,
            mode,
            canonical,
            parallel,
            integration_branch: revision.integration_branch.clone(),
            integration_head: revision.integration_head.clone(),
            integration_relation: revision.integration_relation,
            ahead_commits: revision.ahead_commits,
            behind_commits: revision.behind_commits,
        };
        marker.marker_digest = marker.content_digest();
        Ok(marker)
    }

    fn digest_input(&self) -> ConsoleMarkerDigestInput<'_> {
        ConsoleMarkerDigestInput {
            schema_version: self.schema_version,
            request_id: &self.request_id,
            lease_id: &self.lease_id,
            repository: &self.repository,
            branch: &self.branch,
            commit: &self.commit,
            dirty: self.dirty,
            worktree: &self.worktree,
            worktree_fingerprint: &self.worktree_fingerprint,
            port: self.port,
            mode: self.mode,
            canonical: self.canonical,
            parallel: self.parallel,
            integration_branch: &self.integration_branch,
            integration_head: &self.integration_head,
            integration_relation: self.integration_relation,
            ahead_commits: self.ahead_commits,
            behind_commits: self.behind_commits,
        }
    }

    pub(super) fn content_digest(&self) -> String {
        let bytes = serde_json::to_vec(&self.digest_input())
            .expect("console marker digest input is always serializable");
        format!("{:x}", Sha256::digest(bytes))
    }

    pub fn is_content_addressed(&self) -> bool {
        self.schema_version == CONSOLE_MARKER_SCHEMA_VERSION
            && self.marker_digest == self.content_digest()
    }
}
