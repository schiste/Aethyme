//! Applying a debris plan, which removes what it names.

use super::*;

impl Broker {
    /// Remove what a reviewed plan marked removable. The plan is rebuilt
    /// here, so every owner is judged again at apply time; a plan that no
    /// longer matches the reviewed digest removes nothing.
    pub fn apply_debris_plan(
        &mut self,
        runtime: Option<&dyn ContainerRuntime>,
        confirm: &str,
    ) -> Result<DebrisApplyOutcome, BrokerOpError> {
        let plan = self.debris_plan(runtime);
        if plan.digest != confirm {
            return Ok(DebrisApplyOutcome::StaleDigest {
                expected: confirm.into(),
                current: plan.digest,
            });
        }
        let mut removals = Vec::new();
        let mut kept = 0;
        // Plan items are sorted by id, which puts every `container:` before
        // any `volume:`: a volume is in use while a container still mounts it.
        let mut removable: Vec<&DebrisItem> = Vec::new();
        for item in &plan.items {
            if item.action == DebrisAction::Remove {
                removable.push(item);
            } else {
                kept += 1;
            }
        }
        if !removable.is_empty() {
            let runtime = runtime.ok_or_else(|| BrokerOpError::InvalidCoordinatedOperation {
                reason: "the plan removes runtime resources but no container runtime is available"
                    .into(),
            })?;
            let listed = runtime
                .list_labelled()
                .map_err(|reason| BrokerOpError::InvalidCoordinatedOperation { reason })?;
            for item in removable {
                let Some(resource) = listed
                    .iter()
                    .find(|resource| runtime_id(resource) == item.id)
                else {
                    removals.push(DebrisRemoval {
                        id: item.id.clone(),
                        removed: false,
                        error: Some("no longer reported by the container runtime".into()),
                    });
                    continue;
                };
                let result = runtime.remove(resource);
                if result.is_ok() {
                    let payload = serde_json::json!({
                        "id": item.id,
                        "kind": item.kind,
                        "name": item.name,
                        "gate": item.gate,
                        "run": item.run,
                        "reason": item.reason,
                        "digest": plan.digest,
                    });
                    self.store().append_event(
                        DOCTOR_REMOVED,
                        item.session_id,
                        Some(&payload.to_string()),
                    )?;
                }
                removals.push(DebrisRemoval {
                    id: item.id.clone(),
                    removed: result.is_ok(),
                    error: result.err(),
                });
            }
        }
        Ok(DebrisApplyOutcome::Applied(DebrisApplyReport {
            digest: plan.digest,
            removals,
            kept,
        }))
    }
}
