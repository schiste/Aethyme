//! Matching a gate and its timeouts, and loading gates.

use super::*;

impl Gate {
    /// Whether this gate is triggered by `path`. No triggers = always.
    pub fn matches(&self, path: &str) -> bool {
        match &self.matcher {
            None => true,
            Some(set) => set.is_match(path),
        }
    }

    /// The longest deadline this gate's command can run under: its
    /// `timeout_seconds`, scaled by the largest load multiplier admission
    /// allows (its load threshold, capped at four times) when it is
    /// load-admitted. `None` for a gate with no timeout. A gate waiting for a
    /// resource this gate holds may wait this long for one run of it.
    pub fn longest_timeout_seconds(&self) -> Option<u64> {
        crate::gate_admission::timeout_seconds_for_load(
            self.timeout_seconds,
            self.cost,
            self.max_load_per_cpu,
            Some(f64::MAX),
            Some(1),
        )
    }
}

/// An upper bound, in seconds, on one verification that runs every gate in
/// `gates` in turn, each waiting as long as admission allows (host load, then
/// its resource wait and a bounded wait for a verification slot, once plus
/// once per allowed re-queue) and then running to its longest deadline. A gate
/// with no timeout adds only its waits. Followers of a queued batch wait this
/// long for a live leader.
pub(crate) fn longest_verification_seconds(gates: &[Gate]) -> u64 {
    let rounds = u64::from(MAX_SLOT_WAIT_REQUEUES) + 1;
    gates
        .iter()
        .map(|gate| {
            let round = gate
                .resource_wait_seconds
                .saturating_add(SLOT_WAIT_WHILE_HOLDING_ADMISSION.as_secs());
            crate::gate_admission::load_wait_bound(gate)
                .as_secs()
                .saturating_add(round.saturating_mul(rounds))
                .saturating_add(gate.longest_timeout_seconds().unwrap_or(0))
        })
        .fold(0, u64::saturating_add)
}

/// Load and validate `.aethyme/gates.toml`, sorted cheap-first.
pub fn load_gates(main_root: &Path) -> Result<Vec<Gate>, GateConfigError> {
    // `.aethyme/gates.toml`, `.yaml` or `.yml` (#1223); two twins is an error
    // naming both, from every command that loads gates.
    match aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "gates") {
        Ok(Some((_, text))) => parse_gates(&text),
        Ok(None) => Err(GateConfigError::Missing(
            main_root.join(GATES_CONFIG_RELPATH),
        )),
        Err(error) => Err(GateConfigError::Config(Box::new(error))),
    }
}
