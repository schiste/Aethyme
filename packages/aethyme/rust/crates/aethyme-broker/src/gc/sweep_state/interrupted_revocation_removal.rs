//! Revoking interrupted-path records under a root.

use super::*;

pub(in super::super) struct ScopedArtifactSweepWriter<'a> {
    pub(in super::super) store: &'a mut crate::BrokerStore,
    pub(in super::super) namespace: &'a str,
}

impl ScopedArtifactSweepWriter<'_> {
    pub(in super::super) fn persist_interrupted_paths(
        &mut self,
        paths: &[String],
    ) -> Result<bool, BrokerOpError> {
        persist_interrupted_paths(self.store, self.namespace, paths)
    }
}

pub(in super::super) fn revoke_interrupted_paths_under_root(
    sweep_writer: &mut ScopedArtifactSweepWriter<'_>,
    interrupted_paths: &mut Vec<String>,
    interrupted_paths_valid: &mut bool,
    root: &Path,
    reason: &'static str,
    revoked: &mut Vec<RevokedInterruptedPath>,
    blocked: &mut Vec<BlockedInterruptedPath>,
) -> Result<bool, BrokerOpError> {
    let revoked_paths = interrupted_paths
        .iter()
        .filter(|path| Path::new(path).starts_with(root))
        .cloned()
        .collect::<Vec<_>>();
    if revoked_paths.is_empty() {
        return Ok(true);
    }
    if !*interrupted_paths_valid {
        blocked.extend(
            revoked_paths
                .into_iter()
                .map(|path| BlockedInterruptedPath {
                    path: Some(path),
                    reason: "queue_unavailable_for_revocation",
                }),
        );
        return Ok(false);
    }
    let mut updated_paths = interrupted_paths.clone();
    updated_paths.retain(|path| !revoked_paths.contains(path));
    if sweep_writer.persist_interrupted_paths(&updated_paths)? {
        *interrupted_paths = updated_paths;
        revoked.extend(
            revoked_paths
                .into_iter()
                .map(|path| RevokedInterruptedPath {
                    path,
                    reason,
                    canonical_path: None,
                }),
        );
        Ok(true)
    } else {
        *interrupted_paths_valid = false;
        blocked.extend(
            revoked_paths
                .into_iter()
                .map(|path| BlockedInterruptedPath {
                    path: Some(path),
                    reason: "queue_update_unavailable",
                }),
        );
        Ok(false)
    }
}
