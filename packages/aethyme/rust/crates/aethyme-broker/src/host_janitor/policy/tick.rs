//! Whether a scheduled tick should run a pass.

use super::*;

/// What a scheduled tick does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickDecision {
    /// Nothing: free space is fine and the routine ran recently. The tick
    /// cost one `statvfs` and one small receipt read.
    Idle,
    /// The full tier 0 routine (and any escalation the tier asks for).
    Routine,
    /// Pressure: the tier's own rules, without the daily package-manager GC.
    Escalate,
}

/// The cheap-tick decision: escalate whenever free space is under a
/// threshold, run the routine when it is due, otherwise do nothing. A clock
/// that went backwards makes the routine due.
pub fn decide_tick(
    policy: &Policy,
    tier: Tier,
    last_routine_ms: Option<u64>,
    now_ms: u64,
) -> TickDecision {
    let due = last_routine_ms.is_none_or(|last| {
        now_ms < last || now_ms.saturating_sub(last) >= policy.routine_interval_ms
    });
    match (due, tier) {
        (true, _) => TickDecision::Routine,
        (false, Tier::Routine) => TickDecision::Idle,
        (false, _) => TickDecision::Escalate,
    }
}
