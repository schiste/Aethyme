//! Claiming and releasing a name.

use super::*;

impl Broker {
    /// Claim `name` for `session_id`; see the module docs for the rule.
    pub fn claim_ownership(
        &mut self,
        session_id: i64,
        name: &str,
        purpose: &str,
    ) -> Result<OwnershipClaimReport, BrokerOpError> {
        let name = normalize_claim_name(name)?;
        let purpose = purpose.trim();
        if purpose.is_empty() {
            return Err(BrokerOpError::InvalidOwnershipClaim {
                name,
                reason: "--reason must say what the claim is for".into(),
            });
        }
        let session = self.store_ref().session(session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        let now = crate::clock::epoch_ms();
        let agents = self.agents(now)?;
        let current = self
            .ownership_claim_views(&agents, now)?
            .into_iter()
            .find(|view| view.claim.name == name);
        let replaced = match current {
            Some(view) if view.claim.session_id == session_id => {
                self.store()
                    .take_ownership_claim(&name, session_id, purpose, None, now)?;
                return Ok(OwnershipClaimReport {
                    name,
                    session_id,
                    already_held: true,
                    replaced: None,
                });
            }
            Some(view) if view.working => {
                return Err(BrokerOpError::OwnershipClaimHeld {
                    name,
                    session_id,
                    holder: Box::new(view),
                });
            }
            other => other,
        };
        let taken = self.store().take_ownership_claim(
            &name,
            session_id,
            purpose,
            replaced.as_ref().map(|view| view.claim.session_id),
            now,
        )?;
        if !taken {
            // Someone claimed the name between the read above and the write.
            let agents = self.agents(now)?;
            let holder = self
                .ownership_claim_views(&agents, now)?
                .into_iter()
                .find(|view| view.claim.name == name);
            return match holder {
                Some(holder) => Err(BrokerOpError::OwnershipClaimHeld {
                    name,
                    session_id,
                    holder: Box::new(holder),
                }),
                None => Err(BrokerOpError::InvalidOwnershipClaim {
                    name,
                    reason: "the claim changed hands while it was being taken; retry".into(),
                }),
            };
        }
        Ok(OwnershipClaimReport {
            name,
            session_id,
            already_held: false,
            replaced,
        })
    }

    /// Release `session_id`'s claim on `name`.
    pub fn release_ownership(&mut self, session_id: i64, name: &str) -> Result<(), BrokerOpError> {
        let name = normalize_claim_name(name)?;
        self.store().session(session_id)?;
        if self
            .store()
            .release_ownership_claim(&name, session_id, crate::clock::epoch_ms())?
        {
            Ok(())
        } else {
            Err(BrokerOpError::InvalidOwnershipClaim {
                name,
                reason: format!("session {session_id} holds no claim by that name"),
            })
        }
    }
}
