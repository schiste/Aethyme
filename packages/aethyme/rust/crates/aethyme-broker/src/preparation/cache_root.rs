//! The automatic cache root and outputs.

use super::*;

/// Why an explicit operator preparation-cache root was used instead of the
/// configured or automatic placement.
pub(super) const OPERATOR_ROOT_WINS: &str = "an explicit preparation-cache root takes precedence";

impl Broker {
    /// Resolve `[shared_cache] root = "auto"`: the host root when it shares
    /// `worktree`'s volume (or the volumes cannot be compared), otherwise the
    /// worktree-volume root, falling back to the host root when that root
    /// cannot be initialized there. Nothing is moved or removed: a store left
    /// under the other root keeps serving nothing and ages out through the
    /// storage sweep like any unused digest.
    pub(super) fn auto_preparation_cache_root(
        &self,
        worktree: &Path,
    ) -> Result<
        (
            crate::broker::PreparationCacheRootBinding,
            SharedCacheRoot,
            String,
        ),
        PreparationError,
    > {
        let host = preparation_cache_root_binding_for_broker(self)?;
        if self
            .storage_context()
            .preparation_cache_root_override
            .is_some()
        {
            return Ok((host, SharedCacheRoot::Host, OPERATOR_ROOT_WINS.into()));
        }
        // The host root may not exist yet: compare its nearest existing
        // ancestor, which is on the volume the root will be created on.
        let host_volume_probe = host
            .path
            .ancestors()
            .find(|ancestor| ancestor.exists())
            .map(Path::to_path_buf);
        match host_volume_probe
            .as_deref()
            .and_then(|probe| package_store::same_volume(probe, worktree))
        {
            Some(true) => {
                return Ok((
                    host,
                    SharedCacheRoot::Host,
                    "the host cache root shares the checkout's volume".into(),
                ));
            }
            None => {
                return Ok((
                    host,
                    SharedCacheRoot::Host,
                    "the host cache root's volume could not be compared with the checkout's".into(),
                ));
            }
            Some(false) => {}
        }
        match self.initialize_worktree_volume_preparation_cache_root(worktree) {
            Ok(binding) if package_store::same_volume(&binding.path, worktree) == Some(true) => {
                Ok((
                    binding,
                    SharedCacheRoot::WorktreeVolume,
                    "the host cache root is on another volume than the checkout".into(),
                ))
            }
            Ok(_) => Ok((
                host,
                SharedCacheRoot::Host,
                "the worktree-volume cache root is not on the checkout's volume".into(),
            )),
            Err(error) => Ok((
                host,
                SharedCacheRoot::Host,
                format!("the worktree-volume cache root is unavailable: {error}"),
            )),
        }
    }
}

/// The outermost Git-ignored directories holding the declared outputs of
/// every step, relative to the checkout (see [`output_share::output_roots`]).
pub(super) fn prepared_output_roots(root: &Path, config: &PreparationConfig) -> Vec<String> {
    let repository = crate::git::GitRepo::discover(root).ok();
    output_share::output_roots(
        root,
        config
            .steps
            .iter()
            .flat_map(|step| step.outputs.iter().map(String::as_str)),
        |candidate| {
            repository
                .as_ref()
                .is_some_and(|repository| repository.path_is_ignored(candidate))
        },
    )
}
