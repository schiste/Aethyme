//! A read-only ignored-path listing under a deadline.

use super::*;

impl GitRepo {
    /// Return a complete, bounded listing of Git-ignored paths in this
    /// discovered working-tree checkout. Any timeout, malformed path, output
    /// cap, or failed directory verification is an error rather than a partial
    /// listing.
    ///
    /// This method only identifies collapsed directory roots. A caller that
    /// later reclaims artifacts must perform its own fresh ownership, liveness,
    /// and resource checks under the corresponding admission protocol.
    pub(crate) fn ignored_paths_readonly_until(
        &self,
        deadline: Instant,
    ) -> Result<Vec<GitIgnoredPathEntry>, GitError> {
        const ARGS: &[&str] = &[
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ];

        let deadline = active_git_deadline().map_or(deadline, |active| active.min(deadline));
        ensure_bounded_git_listing_before(deadline, ARGS)?;
        if std::env::vars_os().any(|(key, _)| unsafe_graph_git_environment_key(&key)) {
            return Err(GitError::UntrustedOutput {
                detail: "inherited Git routing overrides make ignored paths unknown".into(),
            });
        }
        require_trustworthy_porcelain()?;
        ensure_bounded_git_listing_before(deadline, ARGS)?;
        let mut command = ignored_paths_git_command(&self.root, ARGS);
        let output = run_git_process_output_limited(
            &mut command,
            ARGS,
            deadline,
            MAX_IGNORED_PATHS_OUTPUT_BYTES,
        )?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: ARGS.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let raw_paths =
            parse_ignored_paths_with_cap(&output.stdout, ARGS, MAX_IGNORED_PATHS_ENTRIES)?;
        ensure_bounded_git_listing_before(deadline, ARGS)?;

        let mut entries = Vec::with_capacity(raw_paths.len());
        for mut raw in raw_paths {
            ensure_bounded_git_listing_before(deadline, ARGS)?;

            let directory_marker = raw.ends_with('/');
            if directory_marker {
                raw.pop();
            }
            validate_relative_git_path(&raw, ARGS)?;
            if raw.len() > MAX_IGNORED_PATH_BYTES {
                return Err(GitError::UntrustedOutput {
                    detail: format!(
                        "git {} returned an ignored path longer than {MAX_IGNORED_PATH_BYTES} bytes",
                        ARGS.join(" ")
                    ),
                });
            }

            let kind = if is_broker_protected_ignored_path(&raw) {
                GitIgnoredPathKind::Protected
            } else if directory_marker
                && ignored_directory_is_real(&self.root, &raw, ARGS, deadline)?
            {
                GitIgnoredPathKind::DirectoryRoot
            } else {
                GitIgnoredPathKind::Other
            };
            entries.push(GitIgnoredPathEntry {
                relative: raw,
                directory_marker,
                kind,
            });
        }

        ensure_bounded_git_listing_before(deadline, ARGS)?;
        Ok(entries)
    }
}
