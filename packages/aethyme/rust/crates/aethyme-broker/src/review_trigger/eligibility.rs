//! The review types a change is eligible for.

use super::*;

/// Review types this change needs, before anything about cost is considered.
///
/// A pure function of the facts: same change, same answer, no history and no
/// clock. That is what makes a policy testable against a repository's existing
/// pull requests before it is ever switched on.
///
/// Author declarations are unioned in rather than consulted as an alternative,
/// which is the mechanism behind "escalate, never waive": the path-derived
/// rules set a floor that no declaration can lower.
pub fn eligible_types(policy: &ReviewTriggerPolicy, facts: &ChangeFacts) -> Vec<EligibleReview> {
    let mut found: BTreeMap<ReviewType, Vec<String>> = BTreeMap::new();
    if !policy.enabled {
        return Vec::new();
    }
    for (index, rule) in policy.rule.iter().enumerate() {
        if !rule.matches(facts) {
            continue;
        }
        for review_type in &rule.require {
            found
                .entry(review_type.clone())
                .or_default()
                .push(rule.label(index));
        }
    }
    for requested in &facts.classification.requested {
        found
            .entry(requested.clone())
            .or_default()
            .push("author declaration".to_string());
    }
    // Applied after matching, not instead of it: the rules a fork's change
    // matched are still reported, next to the reason none of them is spent.
    // An author declaration is excluded too -- a fork's author writes its
    // trailers, and escalating into a reviewer is exactly what must not be
    // theirs to ask for.
    let excluded =
        (facts.from_fork && !policy.include_forks).then(|| FORK_EXCLUDED_WHY.to_string());
    found
        .into_iter()
        .map(|(review_type, because)| EligibleReview {
            review_type,
            because,
            excluded: excluded.clone(),
        })
        .collect()
}
