//! The bounded status a cleanup decision reads.

use super::*;

impl GitRepo {
    pub(super) fn cleanup_status_entries_until_with_limits(
        &self,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
        include_matching_ignored: bool,
    ) -> Result<Vec<([u8; 2], String)>, GitError> {
        let mut args = vec![
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ];
        if include_matching_ignored {
            args.push("--ignored=matching");
        }
        let deadline = active_git_deadline().map_or(deadline, |active| active.min(deadline));
        ensure_bounded_git_listing_before(deadline, &args)?;
        if std::env::vars_os().any(|(key, _)| unsafe_graph_git_environment_key(&key)) {
            return Err(GitError::UntrustedOutput {
                detail: "inherited Git routing overrides make cleanup status unknown".into(),
            });
        }
        require_trustworthy_porcelain()?;
        ensure_bounded_git_listing_before(deadline, &args)?;
        let mut command = ignored_paths_git_command(&self.root, &args);
        let output =
            run_git_process_output_limited(&mut command, &args, deadline, max_output_bytes)?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let entries = parse_porcelain_entries_z_with_path_limit(&output.stdout, max_path_fields)?;
        ensure_bounded_git_listing_before(deadline, &args)?;
        Ok(entries)
    }
}
