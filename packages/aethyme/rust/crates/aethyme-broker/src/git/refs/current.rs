//! The checked-out branch and symbolic refs.

use super::*;

impl GitRepo {
    pub fn current_branch(&self) -> Result<String, GitError> {
        run_git(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])
    }

    /// Resolve a symbolic ref without falling back to the checked-out HEAD.
    pub fn symbolic_ref(&self, name: &str) -> Option<String> {
        crate::git_read::answer(
            &self.root,
            ReadKind::SymbolicRef,
            |git| git.symbolic_ref(name),
            || {
                Ok(run_git(&self.root, &["symbolic-ref", "--quiet", name])
                    .ok()
                    .filter(|value| !value.is_empty()))
            },
        )
        .ok()
        .flatten()
    }

    pub(super) fn symbolic_ref_checked(&self, name: &str) -> Result<Option<String>, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::SymbolicRef,
            |git| git.symbolic_ref(name),
            || program.symbolic_ref(name),
        )
    }

    /// [`Self::symbolic_ref_checked`] answered by Git alone.
    pub(in super::super) fn symbolic_ref_program(
        &self,
        name: &str,
    ) -> Result<Option<String>, GitError> {
        let args = ["symbolic-ref", "--quiet", name];
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = run_git_process_output(command, &args, git_timeout())?;
        if output.status.success() {
            let value = String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_string();
            if value.is_empty() {
                return Err(GitError::UntrustedOutput {
                    detail: format!("git {} returned an empty symbolic ref", args.join(" ")),
                });
            }
            return Ok(Some(value));
        }
        if output.status.code() == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        Err(GitError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        })
    }
}
