//! Reading ranges from Git and from GitHub.

use super::*;

pub(super) fn complete_github_read_output(
    stdout: String,
    stdout_truncated: bool,
) -> Option<String> {
    (!stdout_truncated).then_some(stdout)
}

impl Broker {
    /// A PR's ranges from the commit GitHub reported as its head, when that
    /// commit is on this machine. No ref has to name it: a pruned or moved
    /// remote-tracking ref says nothing about the commit. Without a reported
    /// head, the remote-tracking ref is the best answer.
    pub(super) fn local_pr_ranges(
        &self,
        default: &TrackedDefault,
        pr: &OpenPr,
    ) -> Option<FileRanges> {
        let reference = match pr.head_oid.as_deref() {
            Some(oid) if oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()) => {
                oid.to_string()
            }
            Some(_) => return None,
            None => format!("refs/remotes/{}/{}", default.remote, pr.head),
        };
        let local = self.repo_handle().resolve_ref(&reference)?;
        self.ranges_for_head(default, &local)
    }

    pub(super) fn run_github_read(
        &mut self,
        session_id: i64,
        repository: &str,
        scope: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Option<String> {
        let report = self
            .run_coordinated_operation_at_with_wait(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Github,
                    repository: Some(repository.to_string()),
                    resolved_target: None,
                    scope: Some(scope),
                    declared_effect: Some(OperationEffect::Read),
                    destructive_confirmed: false,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: None,
                    args,
                },
                cwd,
                wait(),
            )
            .ok()?;
        if !report.ok() {
            return None;
        }
        complete_github_read_output(report.stdout, report.stdout_truncated)
    }
}
