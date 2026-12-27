//! The Git operations that move a train's revision.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_train_git_operation(
        &mut self,
        session_id: i64,
        cwd: &Path,
        args: Vec<String>,
        effect: OperationEffect,
        reason: String,
        scope: String,
        target: Option<crate::ResolvedRemoteTarget>,
    ) -> Result<(), BrokerOpError> {
        let report = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id,
                provider: OperationProvider::Git,
                repository: None,
                resolved_target: target,
                scope: Some(scope),
                declared_effect: Some(effect),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(reason),
                args,
            },
            cwd,
            QueueWait::Seconds(60),
        )?;
        if report.command_success {
            Ok(())
        } else {
            Err(train_refused(format!(
                "coordinated train Git operation failed: {}",
                report.stderr.trim()
            )))
        }
    }
}

pub(super) fn set_train_revision(
    workspace: &Path,
    base_sha: &str,
    candidates: &[crate::store::VerifiedTrainSession],
) -> Result<(), String> {
    let mut args = vec!["new".to_owned(), base_sha.to_owned()];
    args.extend(
        candidates
            .iter()
            .map(|candidate| candidate.verified_head.clone()),
    );
    let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    jj_output(workspace, &refs).map(|_| ())
}

pub(super) fn materialize_gate_head(workspace: &Path) -> Result<String, BrokerOpError> {
    let head = jj_output(
        workspace,
        &["log", "-r", "@", "--no-graph", "-T", "commit_id"],
    )
    .map_err(train_refused)?;
    // Colocation normally sets Git HEAD to the first parent of @. Gates
    // use Git commands too, so both HEAD and the files must be the train.
    GitRepo::discover(workspace)?.switch_detached(&head)?;
    Ok(head)
}
