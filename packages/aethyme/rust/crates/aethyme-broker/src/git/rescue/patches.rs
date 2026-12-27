//! The recovery patch of a checkout.

use super::*;

impl GitRepo {
    /// A binary-safe patch of this checkout's staged (`cached`) or unstaged
    /// changes, in the form `git apply` reads back.
    ///
    /// The prefixes, rename detection and diff drivers are pinned rather than
    /// inherited: a user's `diff.noprefix`, `diff.external` or textconv filter
    /// changes what `git diff` prints, and a recovery patch has to apply on a
    /// machine that does not share that configuration. Submodule visibility is
    /// pinned too, so a local ignore setting cannot hide a gitlink pointer change.
    /// Each capture is capped at 64 MiB; larger patches fail closed without
    /// returning truncated output.
    pub fn recovery_patch(&self, cached: bool) -> Result<Vec<u8>, GitError> {
        self.recovery_patch_with_output_limit(cached, MAX_RECOVERY_PATCH_OUTPUT_BYTES)
    }

    pub(in super::super) fn recovery_patch_with_output_limit(
        &self,
        cached: bool,
        max_output_bytes: usize,
    ) -> Result<Vec<u8>, GitError> {
        let mut args = vec![
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
            "diff",
        ];
        args.extend(PINNED_DIFF_FORMAT_ARGS);
        args.extend([
            "--binary",
            "--full-index",
            "--no-renames",
            "--ignore-submodules=none",
        ]);
        // Between index and working tree only an intent-to-add entry shows as
        // added. Those files are archived as untracked (`is_untracked_status`).
        args.push(if cached {
            "--cached"
        } else {
            "--diff-filter=a"
        });
        let mut command = git_command();
        command
            .args(&args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = run_git_process_output_limited(
            &mut command,
            &args,
            Instant::now()
                .checked_add(git_timeout())
                .unwrap_or_else(Instant::now),
            max_output_bytes,
        )?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(output.stdout)
    }

    /// Prove that `staged` and then `unstaged` apply on top of `head`, using a
    /// private index so neither this checkout's index nor its files move.
    ///
    /// The order mirrors how the patches were taken: `git diff --cached` is
    /// HEAD to index, and `git diff` is index to working tree.
    pub fn check_recovery_patches(
        &self,
        head: &str,
        staged: Option<&Path>,
        unstaged: Option<&Path>,
        scratch_index: &Path,
    ) -> Result<(), GitError> {
        let index = scratch_index.to_string_lossy();
        run_git_with_index(&self.root, &index, &["read-tree", head])?;
        if let Some(staged) = staged {
            run_git_with_index(
                &self.root,
                &index,
                &["apply", "--cached", &staged.to_string_lossy()],
            )?;
        }
        if let Some(unstaged) = unstaged {
            run_git_with_index(
                &self.root,
                &index,
                &["apply", "--cached", "--check", &unstaged.to_string_lossy()],
            )?;
        }
        Ok(())
    }
}
