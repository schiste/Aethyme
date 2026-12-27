//! Retargeting a pull request base, with confirmation.

use super::*;

/// Retarget pull request `number` from `from` to `base`, then re-read it:
/// success only when the provider reports the new base. Nothing is written
/// when it already targets `base`, or when it no longer targets `from`.
pub(crate) fn retarget_confirmed<E: PullRequestBaseEffects + ?Sized>(
    effects: &mut E,
    session_id: i64,
    repository: &str,
    number: i64,
    from: &str,
    base: &str,
    cross_session: Option<i64>,
) -> Result<RetargetOutcome, String> {
    let current = effects.current_base(repository, number)?;
    if current == base {
        return Ok(RetargetOutcome::AlreadyTargeted);
    }
    if current != from {
        return Ok(RetargetOutcome::MovedByOther { current });
    }
    effects.set_base(session_id, repository, number, base, cross_session)?;
    let after = effects.current_base(repository, number)?;
    if after != base {
        return Err(format!(
            "pull request #{number} still targets {after} after retargeting it to {base}"
        ));
    }
    Ok(RetargetOutcome::Retargeted)
}

impl PullRequestBaseEffects for BrokerPullRequestBases<'_> {
    fn current_base(&self, repository: &str, number: i64) -> Result<String, String> {
        self.reader
            .pull_request(repository, number)
            .map(|pr| pr.base_branch)
    }

    fn set_base(
        &mut self,
        session_id: i64,
        repository: &str,
        number: i64,
        base: &str,
        cross_session: Option<i64>,
    ) -> Result<(), String> {
        let main_root = self.broker.main_root().to_path_buf();
        let report = self
            .broker
            .run_coordinated_operation_at_with_wait(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Github,
                    repository: Some(repository.to_string()),
                    resolved_target: None,
                    scope: Some(format!("pull-request:{number}")),
                    declared_effect: Some(OperationEffect::Write),
                    destructive_confirmed: false,
                    cross_session,
                    ref_write_acknowledged: false,
                    authorization_reason: Some(
                        "broker-managed stacked pull request base (session stacking)".into(),
                    ),
                    args: vec![
                        "pr".into(),
                        "edit".into(),
                        number.to_string(),
                        "--base".into(),
                        base.to_string(),
                    ],
                },
                &main_root,
                QueueWait::Seconds(60),
            )
            .map_err(|error| error.to_string())?;
        if report.ok() {
            Ok(())
        } else {
            Err(format!(
                "retargeting pull request #{number} to {base} failed (operation {}, {})",
                report.operation.id,
                report.operation.status.as_str()
            ))
        }
    }
}
