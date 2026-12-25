//! The refs at a fetch source.

use super::*;

impl GitRepo {
    /// Observe the configured fetch endpoint through its remote alias. Push
    /// observations instead capture the verified push URL and query it in an
    /// isolated Gitdir with URL rewrites removed. Callers observing publication
    /// must first establish equal fetch/push URLs.
    pub(crate) fn remote_fetch_ref_oids(
        &self,
        remote: &str,
        destinations: &[String],
    ) -> Result<BTreeMap<String, Option<String>>, GitError> {
        self.observe_remote_ref_oids(remote, destinations, false, None)
    }

    pub(super) fn observe_remote_ref_oids(
        &self,
        remote: &str,
        destinations: &[String],
        push_endpoint: bool,
        recorded_repository: Option<&str>,
    ) -> Result<BTreeMap<String, Option<String>>, GitError> {
        self.observe_remote_ref_oids_with_advisory(
            remote,
            destinations,
            push_endpoint,
            recorded_repository,
            None,
        )
        .map(|observation| observation.refs)
    }
}
