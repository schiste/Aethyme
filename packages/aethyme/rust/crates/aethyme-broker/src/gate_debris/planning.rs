//! Planning what gate debris there is.

use super::*;

impl Broker {
    /// Every debris item this repository has across its stores and the
    /// container runtime, read-only.
    pub fn debris_plan(&mut self, runtime: Option<&dyn ContainerRuntime>) -> DebrisPlan {
        let blockers = self.blockers();
        let mut items: Vec<DebrisItem> = blockers
            .blockers
            .iter()
            .map(|blocker| DebrisItem {
                id: blocker.id.clone(),
                kind: blocker.kind.as_str().into(),
                name: blocker.cause.clone(),
                session_id: blocker.session_id,
                gate: None,
                run: None,
                owner: DebrisOwner::Unknown,
                action: DebrisAction::Report,
                reason: "a blocker needs the recovery its store owns; the doctor never clears it"
                    .into(),
                clear: Some(blocker.clear.clone()),
            })
            .collect();
        let mut unavailable = blockers.unavailable;
        match self.stale_worktree_items() {
            Ok(found) => items.extend(found),
            Err(error) => unavailable.push(crate::BlockerSourceError {
                source: "session worktrees",
                error: error.to_string(),
            }),
        }
        let runtime_report = runtime.map(|runtime| match runtime.list_labelled() {
            Ok(resources) => {
                items.extend(self.runtime_items(resources));
                DebrisRuntime {
                    name: runtime.name().into(),
                    available: true,
                    error: None,
                }
            }
            Err(error) => {
                unavailable.push(crate::BlockerSourceError {
                    source: "container runtime",
                    error: error.clone(),
                });
                DebrisRuntime {
                    name: runtime.name().into(),
                    available: false,
                    error: Some(error),
                }
            }
        });
        let removable_count = items
            .iter()
            .filter(|item| item.action == DebrisAction::Remove)
            .count();
        DebrisPlan {
            schema_version: DOCTOR_PLAN_SCHEMA_VERSION,
            digest: plan_digest(&items),
            runtime: runtime_report,
            items,
            removable_count,
            unavailable,
            paired_recovery: blockers.paired_recovery,
        }
    }

    /// The `aethyme.repo` value gate commands in this repository receive.
    pub fn gate_repository_key(&self) -> Option<String> {
        crate::GitRepo::discover(self.main_root())
            .map(|repo| crate::gates::repository_key(&repo).0)
            .ok()
    }
}
