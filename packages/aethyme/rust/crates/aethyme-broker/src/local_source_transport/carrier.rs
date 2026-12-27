//! The Git carrier and its commands.

use super::*;

impl GitCarrier {
    pub fn new(
        broker: &mut Broker,
        session: i64,
        remote: &str,
        destination: &str,
        timeout_seconds: u64,
        reason: &str,
        destructive_authorized: bool,
    ) -> Result<Self, TransportError> {
        if !(1..=300).contains(&timeout_seconds)
            || reason.trim().is_empty()
            || reason.len() > 4096
            || reason.chars().any(char::is_control)
            || !destination.starts_with("refs/heads/")
        {
            return Err(TransportError::Invalid(
                "finite timeout, authorization and full branch ref required".into(),
            ));
        }
        let session_row = broker
            .store()
            .session(session)
            .map_err(crate::BrokerOpError::from)?;
        if session_row.status.is_closed() {
            return Err(TransportError::Invalid("closed session".into()));
        }
        let repo = GitRepo::discover(std::path::Path::new(&session_row.worktree_path))?;
        if repo.git_common_dir()? != broker.repo_handle().git_common_dir()? {
            return Err(TransportError::Invalid(
                "session belongs to another repository".into(),
            ));
        }
        repo.validate_push_destination(destination)?;
        let identity = crate::git::with_git_deadline(Duration::from_secs(timeout_seconds), || {
            repo.resolve_remote_target(remote, None)
        })?;
        if identity.fetch_url != identity.push_url {
            return Err(TransportError::Invalid(
                "this profile requires one identical fetch and push endpoint".into(),
            ));
        }
        let repository_binding =
            ObjectDigest::of(repo.git_common_dir()?.as_os_str().as_encoded_bytes()).hex();
        Ok(Self {
            session,
            repo,
            remote: remote.into(),
            destination: destination.into(),
            identity,
            repository_binding,
            timeout: timeout_seconds,
            reason: reason.into(),
            destructive_authorized,
        })
    }

    pub(crate) fn check_broker(&self, broker: &mut Broker) -> Result<(), TransportError> {
        let s = broker
            .store()
            .session(self.session)
            .map_err(crate::BrokerOpError::from)?;
        if s.status.is_closed()
            || GitRepo::discover(std::path::Path::new(&s.worktree_path))?.git_common_dir()?
                != self.repo.git_common_dir()?
            || broker.repo_handle().git_common_dir()? != self.repo.git_common_dir()?
        {
            return Err(TransportError::Invalid(
                "closed or foreign broker session".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn check(&self) -> Result<(), TransportError> {
        let current = crate::git::with_git_deadline(Duration::from_secs(self.timeout), || {
            self.repo.resolve_remote_target(&self.remote, None)
        })?;
        if current != self.identity {
            return Err(TransportError::Invalid(
                "remote configuration changed".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn command(&self, intent: &Intent, args: Vec<String>) -> CoordinatedCommand {
        CoordinatedCommand {
            session_id: self.session,
            provider: OperationProvider::Git,
            repository: None,
            resolved_target: Some(self.identity.clone()),
            scope: Some(scope(&intent.id)),
            declared_effect: None,
            destructive_confirmed: self.destructive_authorized,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some(self.reason.clone()),
            args,
        }
    }
}
