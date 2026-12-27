//! Filters that would rewrite content.

use super::*;

impl GitRepo {
    /// Whether any clean/smudge filter driver (`filter.<name>.smudge` or
    /// `filter.<name>.process`) is configured for this checkout.
    pub(crate) fn filter_drivers_configured(&self) -> Result<bool, GitError> {
        let args = ["config", "--get-regexp", r"^filter\..*\.(smudge|process)$"];
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = run_git_process_output(command, &args, git_timeout())?;
        match output.status.code() {
            Some(0) => Ok(!output.stdout.is_empty()),
            Some(1) => Ok(false),
            _ => Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            }),
        }
    }

    /// The `paths` that a `filter` attribute applies to.
    pub(crate) fn paths_with_filter_attribute(
        &self,
        paths: &[String],
    ) -> Result<Vec<String>, GitError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
        }
        let output = run_git_bytes_with_stdin(
            &self.root,
            &["check-attr", "-z", "--stdin", "filter"],
            &input,
        )?;
        let fields = output
            .split(|byte| *byte == 0)
            .map(|field| String::from_utf8_lossy(field).into_owned())
            .collect::<Vec<_>>();
        Ok(fields
            .chunks(3)
            .filter(|triple| triple.len() == 3)
            .filter(|triple| triple[2] != "unspecified" && triple[2] != "unset")
            .map(|triple| triple[0].clone())
            .collect())
    }

    /// Tracked paths whose index entry or working file differs from HEAD,
    /// renames reported on both sides and submodules with any change
    /// included. Read-only.
    pub(crate) fn locally_changed_tracked_paths(&self) -> Result<Vec<String>, GitError> {
        let mut paths = std::collections::BTreeSet::new();
        for cached in [false, true] {
            let mut args = vec![
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=none",
            ];
            if cached {
                args.push("--cached");
            }
            args.extend(["HEAD", "--"]);
            paths.extend(parse_nul_paths(&run_git(&self.root, &args)?));
        }
        Ok(paths.into_iter().collect())
    }
}
