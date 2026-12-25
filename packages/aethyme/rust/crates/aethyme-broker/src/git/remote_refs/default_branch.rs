//! The default branch a remote advertises.

use super::*;

/// Default branch advertised by a configured Git remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDefaultBranch {
    pub ref_name: String,
    pub sha: String,
}

impl GitRepo {
    /// Query the remote's advertised HEAD without updating any local ref.
    pub fn remote_default_branch(&self, remote: &str) -> Result<RemoteDefaultBranch, GitError> {
        let output = run_git(&self.root, &["ls-remote", "--symref", remote, "HEAD"])?;
        let ref_name = output
            .lines()
            .find_map(|line| {
                line.strip_prefix("ref: ")
                    .and_then(|rest| rest.split_once('\t'))
                    .filter(|(_, name)| *name == "HEAD")
                    .map(|(name, _)| name.to_string())
            })
            .ok_or_else(|| GitError::Git {
                args: format!("ls-remote --symref {remote} HEAD"),
                stderr: format!("remote {remote:?} did not advertise a symbolic HEAD"),
            })?;
        let sha = output
            .lines()
            .find_map(|line| {
                line.split_once('\t')
                    .filter(|(sha, name)| {
                        *name == "HEAD"
                            && sha.len() == 40
                            && sha.chars().all(|character| character.is_ascii_hexdigit())
                    })
                    .map(|(sha, _)| sha.to_string())
            })
            .ok_or_else(|| GitError::Git {
                args: format!("ls-remote --symref {remote} HEAD"),
                stderr: format!("remote {remote:?} did not advertise a HEAD commit"),
            })?;
        Ok(RemoteDefaultBranch { ref_name, sha })
    }

    /// Resolve two exact refs for one observation. Fall back to Git's
    /// individual commit resolution for odd refs, missing objects or errors.
    pub(crate) fn resolve_commit_ref_pair(
        &self,
        first: &str,
        second: &str,
    ) -> (Option<String>, Option<String>) {
        let args = [
            "for-each-ref",
            "--count=3",
            "--format=%(refname)%00%(objecttype)%00%(objectname)",
            first,
            second,
        ];
        if let Ok(output) = self.run_git_output_limited(&args, 16 * 1024)
            && output.stderr.is_empty()
            && let Ok(text) = std::str::from_utf8(&output.stdout)
            && (text.is_empty() || text.ends_with('\n'))
        {
            let mut pair = (None, None);
            let valid = text.lines().all(|line| {
                let fields: Vec<_> = line.split('\0').collect();
                let [reference, "commit", oid] = fields.as_slice() else {
                    return false;
                };
                let slot = if *reference == first {
                    &mut pair.0
                } else if *reference == second {
                    &mut pair.1
                } else {
                    return false;
                };
                if slot.is_some() || !valid_git_object_id(oid.as_bytes()) {
                    return false;
                }
                *slot = Some(oid.to_string());
                true
            });
            if valid && pair.0.is_some() {
                return pair;
            }
        }
        (self.resolve_ref(first), self.resolve_ref(second))
    }

    pub fn resolve_ref(&self, name: &str) -> Option<String> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::ResolveCommit,
            |git| git.resolve_commit(name),
            || program.resolve_commit(name),
        )
        .ok()
    }
}
