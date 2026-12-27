//! What `origin/HEAD` names.

use super::*;

impl GitRepo {
    /// The default branch `refs/remotes/origin/HEAD` names, as
    /// `(origin/<branch>, commit)`, with no fallback: `Ok(None)` when
    /// `origin/HEAD` is absent. For policy that only the remote's default
    /// branch may supply, never the checked-out branch's upstream. A target
    /// outside `refs/remotes/origin/`, or an `origin/HEAD` that is not
    /// symbolic, is an error.
    pub(crate) fn origin_head_default_checked(&self) -> Result<Option<(String, String)>, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::OriginHeadDefault,
            |git| git.origin_head_default(),
            || program.origin_head_default(),
        )
    }

    /// [`Self::origin_head_default_checked`] answered by Git alone.
    pub(in super::super) fn origin_head_default_program(
        &self,
    ) -> Result<Option<(String, String)>, GitError> {
        const DEFAULT_REF: &str = "refs/remotes/origin/HEAD";
        let listing = self.run_git_output_limited(
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(refname)%00%(symref)%00%(objecttype)%00%(objectname)",
                DEFAULT_REF,
            ],
            4096,
        )?;
        // Git can omit a dangling symbolic ref. Keep the checked slow
        // path for absence, unusual targets and malformed evidence.
        if listing.stderr.is_empty()
            && let Ok(row) = std::str::from_utf8(&listing.stdout)
            && let Some(row) = row.strip_suffix('\n')
            && let [DEFAULT_REF, target, "commit", oid] =
                row.split('\0').collect::<Vec<_>>().as_slice()
            && !target.contains('\n')
            && let Some(short) = target.strip_prefix("refs/remotes/")
            && short.starts_with("origin/")
            && valid_git_object_id(oid.as_bytes())
        {
            return Ok(Some((short.to_string(), oid.to_string())));
        }
        let default_ref = self.symbolic_ref_program(DEFAULT_REF)?;
        if let Some(target) = default_ref {
            if !target.starts_with("refs/remotes/origin/") {
                return Err(GitError::UntrustedOutput {
                    detail: "origin/HEAD does not target an origin remote-tracking branch".into(),
                });
            }
            let commit = self.resolve_commit_checked(&target)?;
            let short = target
                .strip_prefix("refs/remotes/")
                .unwrap_or(&target)
                .to_string();
            return Ok(Some((short, commit)));
        }
        if !listing.stdout.is_empty() || !listing.stderr.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: "refs/remotes/origin/HEAD exists but is not a symbolic default ref".into(),
            });
        }
        Ok(None)
    }
}
