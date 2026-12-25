//! Which classes are over budget, and since when.

use super::*;

impl Ledger {
    /// What is over budget now: `(class or root name, bytes, budget)`.
    pub fn over_budget(&self, budgets: &Budgets) -> Vec<(String, u64, u64)> {
        let mut over = Vec::new();
        for (class, bytes) in self.class_bytes() {
            if let Some(budget) = budgets.class_bytes(class)
                && bytes > budget
            {
                over.push((class.as_str().to_string(), bytes, budget));
            }
        }
        for (repository, bytes) in evict::gate_cache_by_repository(self) {
            let budget = budgets.gate_budget(&repository);
            if bytes > budget {
                over.push((format!("gate_cache:{repository}"), bytes, budget));
            }
        }
        for (kind, bytes) in self.root_bytes() {
            let budget = budgets.root_total(kind);
            if bytes > budget {
                over.push((format!("total:{}", root_kind_name(kind)), bytes, budget));
            }
        }
        over
    }
}

pub fn root_kind_name(kind: RootKind) -> &'static str {
    match kind {
        RootKind::HostState => "host_state",
        RootKind::HostCache => "host_cache",
        RootKind::WorktreeRoot => "worktree_root",
        RootKind::Storage => "storage",
    }
}

/// Record over-budget time for each class. The gate cache is over budget
/// while any repository's gate caches are over that repository's budget.
pub fn update_over_budget_clock(ledger: &mut Ledger, budgets: &Budgets, now: u64) {
    let totals = ledger.class_bytes();
    let gate_over = evict::gate_cache_by_repository(ledger)
        .iter()
        .any(|(repository, bytes)| *bytes > budgets.gate_budget(repository));
    for class in totals.keys().copied().collect::<Vec<_>>() {
        let over = if class == Class::GateCache {
            gate_over
        } else {
            budgets
                .class_bytes(class)
                .is_some_and(|budget| totals.get(&class).copied().unwrap_or(0) > budget)
        };
        let telemetry = ledger.telemetry.entry(class).or_default();
        match (over, telemetry.over_budget_since_ms) {
            (true, None) => telemetry.over_budget_since_ms = Some(now),
            (false, Some(since)) => {
                telemetry.over_budget_ms_total += now.saturating_sub(since);
                telemetry.over_budget_since_ms = None;
            }
            _ => {}
        }
    }
}
