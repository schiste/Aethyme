//! Which debris is stale, and who owns a runtime resource.

use super::*;

impl Broker {
    /// Session worktrees left by sessions that went stale. Reported only:
    /// `finish`/`gc` own their removal and its safety checks.
    pub(super) fn stale_worktree_items(&mut self) -> Result<Vec<DebrisItem>, BrokerOpError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or_default();
        Ok(self
            .agents(now)?
            .into_iter()
            .filter(|agent| agent.derived_status == SessionStatus::Stale)
            .filter(|agent| Path::new(&agent.session.worktree_path).is_dir())
            .map(|agent| DebrisItem {
                id: format!("worktree:{}", agent.session.id),
                kind: "stale_worktree".into(),
                name: agent.session.worktree_path.clone(),
                session_id: Some(agent.session.id),
                gate: None,
                run: None,
                owner: DebrisOwner::Unknown,
                action: DebrisAction::Report,
                reason: "the session went stale with its worktree still on disk".into(),
                clear: Some(format!(
                    "aethyme broker finish --session {}",
                    agent.session.id
                )),
            })
            .collect())
    }

    pub(super) fn runtime_items(&mut self, resources: Vec<RuntimeResource>) -> Vec<DebrisItem> {
        let repository = self.gate_repository_key();
        let run_dir = crate::gates::running_dir(self.main_root());
        let mut items = Vec::new();
        for resource in resources {
            // Another repository's broker judges its own resources.
            if repository.as_deref() != resource.labels.get(LABEL_REPO).map(String::as_str) {
                continue;
            }
            let (owner, reason) = self.runtime_owner(&resource, &run_dir);
            let session_id = resource
                .labels
                .get(LABEL_SESSION)
                .and_then(|value| value.parse().ok());
            let clear = match resource.kind {
                RuntimeResourceKind::Container => {
                    format!(
                        "docker inspect {}",
                        crate::broker::shell_quote(&resource.handle)
                    )
                }
                RuntimeResourceKind::Volume => format!(
                    "docker volume inspect {}",
                    crate::broker::shell_quote(&resource.handle)
                ),
            };
            items.push(DebrisItem {
                id: runtime_id(&resource),
                kind: match resource.kind {
                    RuntimeResourceKind::Container => "container",
                    RuntimeResourceKind::Volume => "volume",
                }
                .into(),
                name: resource.name.clone(),
                session_id,
                gate: resource.labels.get(LABEL_GATE).cloned(),
                run: resource.labels.get(LABEL_RUN).cloned(),
                owner,
                action: if owner == DebrisOwner::Dead {
                    DebrisAction::Remove
                } else {
                    DebrisAction::Report
                },
                reason,
                clear: (owner != DebrisOwner::Dead).then_some(clear),
            });
        }
        // Sorted by id: the digest must not depend on the runtime's listing
        // order, and `doctor apply` removes containers before volumes.
        items.sort_by(|left, right| left.id.cmp(&right.id));
        items
    }

    /// Who owns a labelled resource, and whether its run is over. Anything
    /// short of proof is [`DebrisOwner::Unknown`].
    fn runtime_owner(
        &mut self,
        resource: &RuntimeResource,
        run_dir: &Path,
    ) -> (DebrisOwner, String) {
        let label = |key: &str| {
            resource
                .labels
                .get(key)
                .map(String::as_str)
                .filter(|value| !value.is_empty())
        };
        let (Some(gate), Some(session), Some(run)) =
            (label(LABEL_GATE), label(LABEL_SESSION), label(LABEL_RUN))
        else {
            return (
                DebrisOwner::Unknown,
                format!(
                    "labelled for this repository but missing {LABEL_GATE}, {LABEL_SESSION} or {LABEL_RUN}; its owner cannot be established"
                ),
            );
        };
        let Some(session_id) = session.parse::<i64>().ok().filter(|id| *id > 0) else {
            return (
                DebrisOwner::Unknown,
                format!("{LABEL_SESSION}={session:?} is not a session id"),
            );
        };
        if !valid_gate_name(gate) {
            return (
                DebrisOwner::Unknown,
                format!("{LABEL_GATE}={gate:?} is not a gate name"),
            );
        }
        if self.store().session(session_id).is_err() {
            return (
                DebrisOwner::Unknown,
                format!("session {session_id} is not recorded in this repository"),
            );
        }
        let pidfile = run_dir.join(format!("{session_id}-{gate}.pid"));
        let content = match std::fs::read_to_string(&pidfile) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return (
                    DebrisOwner::Dead,
                    format!("no run of gate {gate} is active for session {session_id}"),
                );
            }
            Err(error) => {
                return (
                    DebrisOwner::Unknown,
                    format!("gate pidfile {} is unreadable: {error}", pidfile.display()),
                );
            }
        };
        let Some(record) = crate::gates::GatePidRecord::parse(&content) else {
            return (
                DebrisOwner::Unknown,
                format!("gate pidfile {} is unreadable", pidfile.display()),
            );
        };
        if !record.names_running_process() {
            return (
                DebrisOwner::Dead,
                format!("the gate {gate} run recorded for session {session_id} has exited"),
            );
        }
        match record.run.as_deref() {
            Some(current) if current == run => (
                DebrisOwner::Live,
                format!("run {run} of gate {gate} is still going"),
            ),
            Some(current) => (
                DebrisOwner::Dead,
                format!("run {run} is over; gate {gate} is now running as run {current}"),
            ),
            None => (
                DebrisOwner::Unknown,
                format!(
                    "a run of gate {gate} is going for session {session_id} but recorded no run id"
                ),
            ),
        }
    }
}
