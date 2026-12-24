//! Coordinated writes through `gh`.

use super::*;

impl SystemGh<'_> {
    pub(super) fn write(
        &mut self,
        scope: String,
        reason: String,
        args: Vec<String>,
    ) -> Result<(String, Option<i64>), String> {
        let Some((broker, session_id)) = self.coordinated.as_mut() else {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            return gh_read(&refs).map(|stdout| (stdout, None));
        };
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id: *session_id,
                provider: crate::OperationProvider::Github,
                repository: args
                    .iter()
                    .position(|a| a == "--repo")
                    .and_then(|i| args.get(i + 1))
                    .cloned(),
                resolved_target: None,
                scope: Some(scope),
                declared_effect: Some(crate::OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(reason),
                args,
            })
            .map_err(|error| error.to_string())?;
        if !report.command_success {
            return Err(format!(
                "coordinated operation {} failed: {}",
                report.operation.id,
                report.stderr.trim()
            ));
        }
        Ok((report.stdout, Some(report.operation.id)))
    }
}
