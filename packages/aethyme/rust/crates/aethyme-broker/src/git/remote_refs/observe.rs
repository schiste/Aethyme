//! One bounded observation of a remote's refs.

use super::*;

impl GitRepo {
    pub(super) fn observe_remote_ref_oids_with_advisory(
        &self,
        remote: &str,
        destinations: &[String],
        push_endpoint: bool,
        recorded_repository: Option<&str>,
        advisory: Option<&str>,
    ) -> Result<RemoteRefObservation, GitError> {
        let patterns = destinations
            .iter()
            .map(String::as_str)
            .chain(advisory)
            .map(str::to_string)
            .collect::<Vec<_>>();
        let display_args = format!("ls-remote --refs <endpoint> {}", patterns.join(" "));
        let output = if push_endpoint {
            let push_url = match recorded_repository {
                Some(repository) => crate::remote_target::inspection_push_url(
                    self, remote, repository,
                )
                .map_err(|_| GitError::Git {
                    args: "inspect recorded push endpoint".into(),
                    stderr: "push endpoint identity could not be verified".into(),
                })?,
                None => run_git(&self.root, &["remote", "get-url", "--push", remote])?,
            };
            exact_push_endpoint_output(&self.root, remote, &push_url, &patterns, &display_args)?
        } else {
            let mut command = git_command();
            command.args(["ls-remote", "--refs", remote]);
            command.args(&patterns).current_dir(&self.root);
            run_git_process_output(command, &[&display_args], git_timeout())?
        };
        if !output.status.success() {
            return Err(GitError::Git {
                args: display_args,
                stderr: "remote ref evidence command failed".into(),
            });
        }
        let output = String::from_utf8_lossy(&output.stdout);
        let mut observed = destinations
            .iter()
            .cloned()
            .map(|destination| (destination, None))
            .collect::<BTreeMap<_, _>>();
        let mut advisory_value = None;
        let mut advisory_ambiguous = false;
        for line in output.lines() {
            let Some((sha, destination)) = line.split_once('\t') else {
                return Err(GitError::Git {
                    args: display_args.clone(),
                    stderr: "remote ref evidence was not a SHA/ref pair".into(),
                });
            };
            if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(GitError::Git {
                    args: display_args.clone(),
                    stderr: "remote ref evidence contained an invalid object ID".into(),
                });
            }
            let Some(slot) = observed.get_mut(destination) else {
                match advisory_line(advisory, destinations, destination) {
                    AdvisoryLine::Exact => {
                        if advisory_value.replace(sha.to_ascii_lowercase()).is_some() {
                            advisory_ambiguous = true;
                        }
                        continue;
                    }
                    AdvisoryLine::TailOnly => continue,
                    AdvisoryLine::NotAdvisory => {}
                }
                return Err(GitError::Git {
                    args: display_args.clone(),
                    stderr: "remote ref evidence contained an unrequested destination".into(),
                });
            };
            if slot.replace(sha.to_ascii_lowercase()).is_some() {
                return Err(GitError::Git {
                    args: display_args.clone(),
                    stderr: "remote ref evidence repeated one destination".into(),
                });
            }
        }
        Ok(RemoteRefObservation {
            refs: observed,
            advisory: (advisory.is_some() && !advisory_ambiguous).then_some(advisory_value),
        })
    }
}
