//! The refs at a push destination.

use super::*;

impl GitRepo {
    /// Validate one fully-qualified destination ref with Git's own grammar.
    pub fn validate_push_destination(&self, destination: &str) -> Result<(), GitError> {
        run_git(&self.root, &["check-ref-format", destination]).map(|_| ())
    }

    /// Observe exact remote refs without updating local tracking refs.
    ///
    /// A successful query that omits a requested ref proves that ref is
    /// absent. Any command, parse, duplicate, or unexpected-ref failure makes
    /// the complete observation unavailable; callers must not classify from a
    /// partial parse.
    pub fn remote_ref_oids(
        &self,
        remote: &str,
        destinations: &[String],
    ) -> Result<BTreeMap<String, Option<String>>, GitError> {
        self.observe_remote_ref_oids(remote, destinations, true, None)
    }

    /// As [`Self::remote_ref_oids`], and read one `advisory` ref in the same
    /// `ls-remote`: one more pattern on the call the caller makes anyway, so
    /// it costs no extra round trip.
    ///
    /// The advisory ref can never weaken the evidence for `destinations`.
    /// Their map is built exactly as [`Self::remote_ref_oids`] builds it; a
    /// line only the advisory pattern matched (Git matches patterns by path
    /// tail) is set aside rather than failing the read, and an advisory ref
    /// that is itself a destination is not asked for twice. The advisory
    /// value is `None` when it is ambiguous, `Some(None)` when the remote
    /// does not have it, and `Some(Some(oid))` otherwise.
    pub(crate) fn remote_ref_oids_with_advisory(
        &self,
        remote: &str,
        destinations: &[String],
        advisory: &str,
    ) -> Result<RemoteRefObservation, GitError> {
        if destinations
            .iter()
            .any(|destination| destination == advisory)
        {
            let refs = self.observe_remote_ref_oids(remote, destinations, true, None)?;
            let advisory = refs.get(advisory).cloned();
            return Ok(RemoteRefObservation { refs, advisory });
        }
        self.observe_remote_ref_oids_with_advisory(remote, destinations, true, None, Some(advisory))
    }

    /// Bind the endpoint actually queried to the original operation identity.
    pub(crate) fn checked_push_remote_ref_oids(
        &self,
        remote: &str,
        recorded_repository: &str,
        destinations: &[String],
    ) -> Result<BTreeMap<String, Option<String>>, GitError> {
        self.observe_remote_ref_oids(remote, destinations, true, Some(recorded_repository))
    }
}
