//! Completing a claim and following its leader.

use super::*;

impl Ticket {
    pub(in super::super) fn complete(
        &self,
        receipt: Option<Receipt>,
    ) -> io::Result<Option<Receipt>> {
        self.edit(CLAIM_DEADLINE, false, |state| {
            let claim = state
                .claims
                .iter_mut()
                .find(|claim| claim.leader == self.waiter && claim.result.is_none())?;
            let receipt = receipt.filter(|receipt| {
                claim
                    .members
                    .iter()
                    .all(|member| member.alive(&self.directory))
                    && receipt
                        .members
                        .iter()
                        .eq(claim.members.iter().map(|waiter| &waiter.member))
            });
            claim.result = Some(
                receipt
                    .clone()
                    .map_or(Completion::Fallback, Completion::Verified),
            );
            receipt
        })
    }

    pub(in super::super) fn has_claim(&self) -> io::Result<bool> {
        self.observe(|claim| claim.is_some())
    }

    pub(in super::super) fn claim_is_live(&self) -> bool {
        self.observe(|claim| {
            claim.is_some_and(|claim| {
                claim.result.is_none()
                    && claim
                        .members
                        .iter()
                        .all(|member| member.alive(&self.directory))
            })
        })
        .unwrap_or(false)
    }

    /// Wait only for an accepted leader, with no slot held, while it is alive
    /// and for at most `deadline` ([`follow_deadline`]). Failures and crashed
    /// leaders send the original submit down its ordinary path once.
    pub(in super::super) fn follow(&self, deadline: Duration) -> Option<Receipt> {
        let started = Instant::now();
        loop {
            if !self.waiter.alive(&self.directory) {
                return None;
            }
            let outcome = self
                .observe(|claim| {
                    let Some(claim) = claim else {
                        return Handoff::Fallback;
                    };
                    match &claim.result {
                        Some(Completion::Verified(receipt)) => Handoff::Verified(receipt.clone()),
                        Some(Completion::Fallback) => Handoff::Fallback,
                        None if claim.leader.alive(&self.directory)
                            && claim
                                .members
                                .iter()
                                .all(|member| member.alive(&self.directory)) =>
                        {
                            Handoff::Pending
                        }
                        None => Handoff::Fallback,
                    }
                })
                .ok()?;
            match outcome {
                Handoff::Verified(receipt) => return Some(receipt),
                Handoff::Fallback => return None,
                Handoff::Pending if started.elapsed() >= deadline => return None,
                Handoff::Pending => std::thread::sleep(Duration::from_millis(125)),
            }
        }
    }
}
