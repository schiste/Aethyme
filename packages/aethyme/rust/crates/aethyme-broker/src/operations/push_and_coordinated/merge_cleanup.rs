//! Cleaning up after a pull request merge.

use super::*;

impl Broker {
    pub(super) fn cleanup_after_github_pull_request_merge(
        &mut self,
        session_id: i64,
        repository: Option<&str>,
    ) -> PostMergeCleanupReport {
        let Some(repository) = repository else {
            return deferred_post_merge_cleanup(
                None,
                None,
                "the successful GitHub merge had no canonical repository assertion",
                None,
            );
        };
        let Some((upstream_ref, _)) = self.repo_handle().tracking_upstream() else {
            return deferred_post_merge_cleanup(
                None,
                None,
                "the primary branch has no configured fetched upstream",
                None,
            );
        };
        let Some((remote, branch)) = tracking_upstream_parts(&upstream_ref) else {
            return deferred_post_merge_cleanup(
                Some(upstream_ref.clone()),
                None,
                "the configured upstream is not a remote-tracking branch",
                Some(format!(
                    "aethyme broker advanced integration reconcile --upstream {upstream_ref} --dry-run"
                )),
            );
        };
        let destination = format!("refs/remotes/{remote}/{branch}");
        let source = format!("refs/heads/{branch}");
        let fetch_args = git_scopes::canonical_fetch_args(remote, branch)
            .filter(|args| {
                self.store()
                    .session(session_id)
                    .ok()
                    .is_some_and(|session| {
                        git_scopes::validate_repository(
                            Path::new(&session.worktree_path),
                            args,
                            AdmissionDeadline::start(QueueWait::Seconds(5)),
                            repository,
                            false,
                        )
                        .is_ok()
                    })
            })
            .unwrap_or_else(|| {
                vec![
                    "fetch".into(),
                    remote.to_string(),
                    format!("{source}:{destination}"),
                ]
            });
        let fetch = self.run_coordinated_operation(CoordinatedCommand {
            session_id,
            provider: OperationProvider::Git,
            repository: Some(repository.to_string()),
            resolved_target: None,
            scope: Some(format!("ref:{destination}")),
            declared_effect: None,
            destructive_confirmed: false,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some(
                "refresh the tracked target after an authorized pull-request merge".into(),
            ),
            args: fetch_args,
        });
        let fetch = match fetch {
            Ok(fetch) if fetch.ok() => fetch,
            Ok(fetch) => {
                return deferred_post_merge_cleanup(
                    Some(upstream_ref),
                    Some(fetch.operation.id),
                    "the pull request merged, but refreshing its target branch did not complete successfully",
                    Some(format!(
                        "aethyme broker advanced operations show {}",
                        fetch.operation.id
                    )),
                );
            }
            Err(error) => {
                return deferred_post_merge_cleanup(
                    Some(upstream_ref.clone()),
                    None,
                    &format!(
                        "the pull request merged, but the tracked target could not be refreshed: {error}"
                    ),
                    Some(format!(
                        "aethyme broker advanced integration reconcile --upstream {upstream_ref} --dry-run"
                    )),
                );
            }
        };

        // The default branch just moved: a declared prebuild can start now.
        crate::environments::prebuild::nudge_after_fetch(self.main_root());
        // Nothing lands through integration: local promotion was removed, so
        // there is no layer to clean and the ref is not moved. The default
        // branch fetched above is what new work starts from.
        PostMergeCleanupReport {
            state: PostMergeCleanupState::NotNeeded,
            upstream_ref: Some(upstream_ref),
            fetch_operation_id: Some(fetch.operation.id),
            cleanup: None,
            explanation: "this repository does not promote, so it keeps no integration layer \
                          to clean; the refreshed default branch is the base"
                .into(),
            next_action: None,
        }
    }
}
