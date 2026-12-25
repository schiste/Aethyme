//! The time budgets of a reclaim.

/// Shortens the whole-root discovery budget to this many milliseconds.
const RECLAIM_DISCOVERY_BUDGET_VARIABLE: &str = "AETHYME_RECLAIM_PLAN_DISCOVERY_BUDGET_MS";

/// Shortens the whole-root sizing budget to this many milliseconds.
const RECLAIM_SIZING_BUDGET_VARIABLE: &str = "AETHYME_RECLAIM_PLAN_SIZING_BUDGET_MS";

pub(super) fn reclaim_discovery_budget() -> std::time::Duration {
    whole_root_budget(
        crate::reclaim::WHOLE_ROOT_DISCOVERY_BUDGET,
        RECLAIM_DISCOVERY_BUDGET_VARIABLE,
    )
}

pub(super) fn reclaim_sizing_budget() -> std::time::Duration {
    whole_root_budget(
        crate::reclaim::WHOLE_ROOT_SIZING_BUDGET,
        RECLAIM_SIZING_BUDGET_VARIABLE,
    )
}

/// A budgeted whole-root plan's budget: `default`, or shorter when
/// `variable` names fewer milliseconds. It is how the end-to-end tests make a
/// partial plan without a root large enough to exhaust 60 s, and an operator
/// may use it to get a quicker look.
fn whole_root_budget(default: std::time::Duration, variable: &str) -> std::time::Duration {
    shortened_budget(default, std::env::var(variable).ok().as_deref())
}

/// `default`, or `value` milliseconds when that parses and is shorter. A
/// value can only shorten a budget, never lengthen or lift it: a shorter
/// discovery budget yields a partial plan, which is never confirmable, and a
/// shorter sizing budget yields unmeasured sizes, which authorize nothing.
/// `--full-scan` is the only way to lift a budget.
pub(super) fn shortened_budget(
    default: std::time::Duration,
    value: Option<&str>,
) -> std::time::Duration {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .map_or(default, |shorter| shorter.min(default))
}
