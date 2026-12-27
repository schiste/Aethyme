//! Whether a running gate keeps a checkout.

use super::*;

/// Run-directory entries the per-session gate inventory may read before it
/// reports itself unknown, which keeps the checkout.
const SESSION_GATE_INVENTORY_ENTRY_BUDGET: usize = 4096;

/// The repository's running-gate witnesses, read lazily like the process
/// table above. Selection shares one across its pass, so the gate pidfiles and
/// owner locks are read once per pass rather than once per checkout;
/// revalidation gives each checkout its own instance under the lifecycle
/// claim, so a removal is only ever authorized by a read made immediately
/// before it.
#[derive(Default)]
pub(super) struct GateWitnessSnapshot {
    pub(super) witnesses: Option<Vec<ResolvedGateWitness>>,
    /// The strict per-session inventory, read with the witnesses' freshness:
    /// once per selection pass, fresh for each checkout at revalidation. The
    /// inner `None` is an inventory that could not complete (unknown).
    pub(super) session_inventory: Option<Option<crate::gates::CheckedSessionGates>>,
    pub(super) stats: AutoCleanupGateChecks,
    pub(super) elapsed: Duration,
}

/// A witness with its recorded checkout resolved once per read.
pub(super) struct ResolvedGateWitness {
    pub(super) witness: crate::gates::RunningGateWitness,
    pub(super) checkout: Option<ResolvedWorktreePath>,
}

/// Whom one running-gate witness keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GateAttribution {
    /// It names one of the checkout's own sessions.
    OwnSession,
    /// Its recorded checkout is the judged one, inside it or contains it.
    Path,
    /// Its recorded checkout is positively some other checkout.
    Elsewhere,
    /// Nothing identifies where it runs: it keeps every checkout.
    Unknown,
}

/// Attribute one witness to the judged checkout. Only a recorded checkout
/// that resolves disjoint from the candidate, with neither path nor Git
/// directory overlapping, sets a gate aside; everything else keeps it.
pub(super) fn attribute_gate_witness(
    witness: &crate::gates::RunningGateWitness,
    resolved: Option<&ResolvedWorktreePath>,
    candidate: &ResolvedWorktreePath,
    cohort: &[i64],
) -> GateAttribution {
    if witness
        .session_id
        .is_some_and(|session| cohort.contains(&session))
    {
        return GateAttribution::OwnSession;
    }
    match (&witness.checkout, resolved) {
        (crate::gates::GateWitnessCheckout::Recorded(_), Some(resolved)) => {
            match live_worktree_overlap(candidate, resolved) {
                LiveOverlapEvidence::Overlap => GateAttribution::Path,
                LiveOverlapEvidence::Unknown => GateAttribution::Unknown,
                LiveOverlapEvidence::Disjoint => GateAttribution::Elsewhere,
            }
        }
        _ => GateAttribution::Unknown,
    }
}

impl GateWitnessSnapshot {
    /// Why a running gate keeps `candidate`, or `None` when every running
    /// gate is positively identified as running somewhere else.
    ///
    /// A gate keeps the checkout when one of its own sessions (`cohort`)
    /// runs it, when its recorded checkout overlaps the candidate, or when
    /// nothing identifies its checkout: an older binary's record, an
    /// unreadable or malformed one, or a per-session inventory that could not
    /// complete. Only the last kind can keep a checkout no gate is using, and
    /// it keeps every candidate exactly as the repository-wide check did.
    pub(super) fn keep_reason(
        &mut self,
        main_root: &Path,
        candidate: &ResolvedWorktreePath,
        cohort: &[i64],
    ) -> Option<String> {
        let started = Instant::now();
        let reason = self.judge(main_root, candidate, cohort);
        let elapsed = started.elapsed();
        self.elapsed += elapsed;
        self.stats.elapsed_ms = duration_ms(Some(self.elapsed));
        crate::phase_telemetry::add("auto_cleanup_gate_check", elapsed);
        reason
    }

    fn judge(
        &mut self,
        main_root: &Path,
        candidate: &ResolvedWorktreePath,
        cohort: &[i64],
    ) -> Option<String> {
        self.stats.checks = self.stats.checks.saturating_add(1);
        if self.witnesses.is_none() {
            self.stats.scans = self.stats.scans.saturating_add(1);
            let read = crate::gates::running_gate_witnesses_until(main_root, || false, None)
                .expect("unbounded gate witness scan completes");
            self.witnesses = Some(
                read.into_iter()
                    .map(|witness| {
                        let resolved = match &witness.checkout {
                            crate::gates::GateWitnessCheckout::Recorded(path) => {
                                Some(ResolvedWorktreePath::resolve(path))
                            }
                            crate::gates::GateWitnessCheckout::Unknown => None,
                        };
                        ResolvedGateWitness {
                            witness,
                            checkout: resolved,
                        }
                    })
                    .collect(),
            );
        }
        let witnesses = self.witnesses.as_deref().unwrap_or_default();
        let mut own_session = None;
        let mut path = None;
        let mut unknown = None;
        for ResolvedGateWitness {
            witness,
            checkout: resolved,
        } in witnesses
        {
            self.stats.gates_seen = self.stats.gates_seen.saturating_add(1);
            match attribute_gate_witness(witness, resolved.as_ref(), candidate, cohort) {
                GateAttribution::OwnSession => {
                    self.stats.attributed_here = self.stats.attributed_here.saturating_add(1);
                    crate::phase_telemetry::add("auto_cleanup_gate_own_session", Duration::ZERO);
                    own_session = own_session.or_else(|| Some(witness.evidence.clone()));
                }
                GateAttribution::Path => {
                    self.stats.attributed_here = self.stats.attributed_here.saturating_add(1);
                    crate::phase_telemetry::add("auto_cleanup_gate_path", Duration::ZERO);
                    path = path.or_else(|| Some(witness.evidence.clone()));
                }
                GateAttribution::Elsewhere => {
                    self.stats.attributed_elsewhere =
                        self.stats.attributed_elsewhere.saturating_add(1);
                    crate::phase_telemetry::add("auto_cleanup_gate_elsewhere", Duration::ZERO);
                }
                GateAttribution::Unknown => {
                    self.stats.unknown_owner = self.stats.unknown_owner.saturating_add(1);
                    crate::phase_telemetry::add("auto_cleanup_gate_unknown_owner", Duration::ZERO);
                    unknown = unknown.or_else(|| Some(witness.evidence.clone()));
                }
            }
        }
        if let Some(evidence) = own_session {
            return Some(format!("{GATE_RUNNING_OWN_SESSION}: {evidence}"));
        }
        // The strict per-session inventory guarded retirement uses: it also
        // counts a gate whose leader exited while its process group lives on,
        // and anything it cannot read or verify is unknown, never "idle".
        let inventory = self.session_inventory.get_or_insert_with(|| {
            crate::gates::checked_session_gate_inventory_all_until(
                main_root,
                || false,
                SESSION_GATE_INVENTORY_ENTRY_BUDGET,
            )
        });
        let mut inventory_unknown = false;
        for &session in cohort {
            let gates = inventory
                .as_ref()
                .and_then(|inventory| inventory.session(session));
            match gates {
                Some(gates) if gates.is_empty() => {}
                Some(gates) => {
                    return Some(format!(
                        "{GATE_RUNNING_OWN_SESSION}: session {session} is running gate {}",
                        gates.join(", ")
                    ));
                }
                None => {
                    inventory_unknown = true;
                    unknown = unknown.or_else(|| {
                        Some(format!(
                            "the gate records of session {session} could not be verified"
                        ))
                    });
                }
            }
        }
        if inventory_unknown {
            self.stats.inventory_unknown = self.stats.inventory_unknown.saturating_add(1);
            crate::phase_telemetry::add("auto_cleanup_gate_inventory_unknown", Duration::ZERO);
        }
        if let Some(evidence) = path {
            return Some(format!("{GATE_RUNNING_PATH}: {evidence}"));
        }
        unknown.map(|evidence| format!("{GATE_RUNNING_UNKNOWN_OWNER}: {evidence}"))
    }
}
