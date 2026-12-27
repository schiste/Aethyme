//! Choosing what to evict.

use super::*;

/// Gate cache bytes per repository, from the ledger's children.
pub fn gate_cache_by_repository(ledger: &Ledger) -> BTreeMap<String, u64> {
    let mut totals = BTreeMap::new();
    for item in ledger
        .items
        .iter()
        .filter(|item| item.class == Class::GateCache && item.measured)
    {
        for child in &item.children {
            if let Some((repository, _)) = child.name.split_once('/') {
                *totals.entry(repository.to_string()).or_insert(0) += child.bytes;
            }
        }
    }
    totals
}

/// What a pass may remove, in removal order. `aggressive` (a root over its
/// total or a volume below its floor) evicts regenerable children down to
/// nothing, still keeping every child used within its idle time, the most
/// recently used gate cache per kind and every unlanded archive.
pub fn plan(
    ledger: &Ledger,
    budgets: &Budgets,
    now: u64,
    aggressive: &BTreeSet<RootKind>,
) -> Vec<Candidate> {
    let mut expired = Vec::new();
    let mut archives_expired = Vec::new();
    let mut over = Vec::new();
    let class_bytes = ledger.class_bytes();
    for item in ledger.items.iter().filter(|item| item.measured) {
        let pressing = aggressive.contains(&item.root_kind);
        match super::super::entry_policy(item.class, &item.name) {
            Policy::ReportOnly(_) => {}
            Policy::ExpireEntry { age } => {
                if item.newest_ms > 0 && now.saturating_sub(item.newest_ms) > duration_ms(age) {
                    expired.push(Candidate {
                        class: item.class,
                        root_kind: item.root_kind,
                        root: item.root.clone(),
                        relative: item.name.clone(),
                        bytes: item.bytes,
                        newest_ms: item.newest_ms,
                        reason: Reason::Expired,
                        expires_ms: None,
                        allow_unlanded: false,
                    });
                }
            }
            policy @ (Policy::LruChildren { .. } | Policy::DailyChildren { .. }) => {
                let Some(rule) = ChildRule::of(policy) else {
                    continue;
                };
                let mut idle_children: Vec<(&Child, u64)> = Vec::new();
                for child in &item.children {
                    match child_fate(child, rule, now) {
                        ChildFate::Keep => {}
                        ChildFate::Expired => {
                            expired.push(child_candidate(item, child, Reason::Expired));
                        }
                        ChildFate::Idle { used } => idle_children.push((child, used)),
                    }
                }
                let budget = if pressing {
                    0
                } else {
                    budgets.class_bytes(item.class).unwrap_or(u64::MAX)
                };
                if class_bytes.get(&item.class).copied().unwrap_or(0) > budget {
                    idle_children.sort_by_key(|(_, used)| *used);
                    over.extend(
                        idle_children
                            .into_iter()
                            .map(|(child, _)| child_candidate(item, child, Reason::OverBudget)),
                    );
                }
            }
            Policy::GateCache => {
                // Entries unused for the artifact max age go whatever the
                // budget; the rest are judged for budget.
                expired.extend(
                    item.children
                        .iter()
                        .filter(|child| gate_entry_expired(child, budgets, now))
                        .map(|child| child_candidate(item, child, Reason::Expired)),
                );
                over.extend(plan_gate_cache(item, budgets, pressing, now));
            }
            Policy::RecoveryArchives => {
                // Pressure does not empty this budget: below a volume's
                // floor, the archive floor removes the oldest removable
                // archives only until free space is back at it, paced
                // (`archive_floor`), instead of every landed one at once.
                let budget = budgets.recovery_archives_bytes;
                let over_budget = class_bytes.get(&item.class).copied().unwrap_or(0) > budget;
                // Oldest by manifest creation; one without it is kept.
                let mut children: Vec<(&Child, u64)> = item
                    .children
                    .iter()
                    .filter_map(|child| child.created_ms.map(|created| (child, created)))
                    .collect();
                children.sort_by_key(|(_, created)| *created);
                for (child, created) in children {
                    let notice = ledger.archive_notices.get(&child.name);
                    let deletable = !ledger.age_frozen
                        && super::super::archive_deletable(child, budgets, notice, now);
                    match super::super::archive_expiry(child, budgets) {
                        // An age rule: whatever the budget, landed or not,
                        // once its notice was served.
                        Some(expires) if deletable => {
                            let mut candidate = child_candidate(item, child, Reason::Expired);
                            candidate.newest_ms = created;
                            candidate.expires_ms = Some(expires);
                            candidate.allow_unlanded = budgets.expire_unlanded_archives;
                            archives_expired.push(candidate);
                        }
                        _ if over_budget => {
                            over.push(child_candidate(item, child, Reason::OverBudget));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    expired.sort_by_key(|candidate| candidate.newest_ms);
    // Archives expire oldest first (they were sorted by creation).
    expired.extend(archives_expired);
    expired.extend(over);
    expired
}

/// Whether a gate cache entry (`<repository>/<key>`) was unused for the
/// artifact max age: its newest change (every gate rebuilds the workspace
/// members it tests into it, #391) is that old. Unknown recency, or the
/// max age off, is not expired.
pub fn gate_entry_expired(child: &Child, budgets: &Budgets, now: u64) -> bool {
    budgets.artifact_max_age().is_some_and(|max_age| {
        last_used(child).is_some_and(|used| now.saturating_sub(used) >= duration_ms(max_age))
    })
}

/// How long the most recently used entry of a gate kind must be unused
/// before it goes for budget (outside pressure): its next gate rebuilds from
/// nothing, so an entry in daily use is kept.
pub const GATE_CACHE_LAST_ENTRY_IDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// Over budget, all but the most recently used entry per gate kind, least
/// recently used first; then, still least recently used first, the most
/// recently used entries of the other kinds unused for
/// [`GATE_CACHE_LAST_ENTRY_IDLE`] (any time under pressure). The
/// repository's most recently used entry, and one of unknown recency, are
/// always kept. The pass stops removing once the repository is within budget.
fn plan_gate_cache(item: &Item, budgets: &Budgets, pressing: bool, now: u64) -> Vec<Candidate> {
    let mut by_repository: BTreeMap<&str, Vec<&Child>> = BTreeMap::new();
    for child in &item.children {
        if gate_entry_expired(child, budgets, now) {
            continue;
        }
        if let Some((repository, _)) = child.name.split_once('/') {
            by_repository.entry(repository).or_default().push(child);
        }
    }
    let mut candidates = Vec::new();
    for (repository, children) in &by_repository {
        let total: u64 = children.iter().map(|child| child.bytes).sum();
        if !pressing && total <= budgets.gate_budget(repository) {
            continue;
        }
        let mut newest_per_kind: BTreeMap<&str, (u64, &str)> = BTreeMap::new();
        for child in children {
            let key = child.name.split_once('/').map_or("", |(_, key)| key);
            let kind = crate::gate_cache_gc::cache_kind(key);
            // Unknown recency counts as most recent: it is kept.
            let used = last_used(child).unwrap_or(u64::MAX);
            let entry = newest_per_kind
                .entry(kind)
                .or_insert((used, child.name.as_str()));
            if used > entry.0 {
                *entry = (used, child.name.as_str());
            }
        }
        let keep: BTreeSet<&str> = newest_per_kind.values().map(|(_, name)| *name).collect();
        let mut evict: Vec<&&Child> = children
            .iter()
            .filter(|child| !keep.contains(child.name.as_str()) && last_used(child).is_some())
            .collect();
        evict.sort_by_key(|child| last_used(child).unwrap_or(u64::MAX));
        candidates.extend(
            evict
                .into_iter()
                .map(|child| child_candidate(item, child, Reason::OverBudget)),
        );
        // Last resort: whole entries of other kinds, never the most
        // recently used one of the repository.
        let newest = children
            .iter()
            .max_by_key(|child| last_used(child).unwrap_or(u64::MAX))
            .map(|child| child.name.as_str());
        let mut last: Vec<(&Child, u64)> = children
            .iter()
            .filter(|child| {
                keep.contains(child.name.as_str()) && Some(child.name.as_str()) != newest
            })
            .filter_map(|child| last_used(child).map(|used| (*child, used)))
            .filter(|(_, used)| {
                pressing || now.saturating_sub(*used) >= duration_ms(GATE_CACHE_LAST_ENTRY_IDLE)
            })
            .collect();
        last.sort_by_key(|(_, used)| *used);
        candidates.extend(
            last.into_iter()
                .map(|(child, _)| child_candidate(item, child, Reason::OverBudget)),
        );
    }
    candidates
}
