//! What becomes of one child.

use super::*;

/// What the plan does with one child of an entry evicted child by child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ChildFate {
    Keep,
    /// Goes whatever the budget.
    Expired,
    /// Goes while its class is over budget, least recently used first.
    Idle {
        used: u64,
    },
}

/// The fate of `child` under `rule` at `now`. Unknown recency is not
/// "oldest": such a child is kept. A past day's child goes once unchanged
/// for its idle time and is never budget-evicted before; today's is kept.
pub(in super::super) fn child_fate(child: &Child, rule: ChildRule, now: u64) -> ChildFate {
    let Some(used) = last_used(child) else {
        return ChildFate::Keep;
    };
    let age = now.saturating_sub(used);
    if rule.past_day_idle.is_some()
        && crate::node_compile_cache::past_day(&child.name, now).is_some()
    {
        return match rule.idle_for(&child.name, now) {
            Ok(idle) if age >= duration_ms(idle) => ChildFate::Expired,
            _ => ChildFate::Keep,
        };
    }
    if rule.expire.is_some_and(|expire| age > duration_ms(expire)) {
        ChildFate::Expired
    } else if age >= duration_ms(rule.idle) {
        ChildFate::Idle { used }
    } else {
        ChildFate::Keep
    }
}
