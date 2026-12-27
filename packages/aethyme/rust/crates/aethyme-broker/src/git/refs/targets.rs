//! What a remote command would act on.

use super::*;

impl GitRepo {
    /// Resolve a configured remote to one credential-free coordination target.
    pub fn resolve_remote_target(
        &self,
        remote: &str,
        caller_assertion: Option<&str>,
    ) -> Result<crate::ResolvedRemoteTarget, crate::RemoteTargetError> {
        crate::remote_target::resolve_remote_target(self, remote, caller_assertion)
    }

    /// Resolve the one configured remote targeted by a Git command.
    pub fn resolve_remote_command_target(
        &self,
        args: &[String],
        caller_assertion: Option<&str>,
    ) -> Result<crate::ResolvedRemoteTarget, crate::RemoteTargetError> {
        crate::remote_target::resolve_remote_command_target(self, args, caller_assertion)
    }

    /// Resolve one explicit push source expression to the exact object ID Git
    /// would advertise to the remote. The object is not peeled: annotated tag
    /// refs must compare against their tag object, not the tagged commit.
    pub fn resolve_push_source(&self, source: &str) -> Result<String, GitError> {
        run_git(
            &self.root,
            &["rev-parse", "--verify", &format!("{source}^{{object}}")],
        )
    }

    /// Fully-qualified ref name a revision denotes, e.g. `main` or `HEAD` ->
    /// `refs/heads/main`. Returns `None` when the revision is not a ref (a raw
    /// SHA), is ambiguous, or does not resolve.
    ///
    /// Used to make a push refspec written without an explicit destination
    /// planable. Git pushes such a refspec to the ref of the same name on the
    /// remote, so the destination is derivable locally and does not need to be
    /// guessed from the command line.
    pub fn full_ref_name(&self, revision: &str) -> Option<String> {
        let name = run_git(
            &self.root,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--quiet",
                revision,
            ],
        )
        .ok()?;
        let name = name.trim();
        // A raw SHA resolves to itself rather than a ref name; only a real ref
        // yields a destination we may push to.
        (!name.is_empty() && name.starts_with("refs/")).then(|| name.to_string())
    }
}
