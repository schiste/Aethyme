//! What the matching rules ask for.

use super::*;

/// The waivers and labels the matching rules ask for (#584).
///
/// Deterministic: rules in file order, one entry per type. `eligible` is what
/// [`eligible_types`] found; a type in it is required by some rule or
/// declaration, and `require` beats `waive`. A rule that may match, on a fact
/// nobody read, waives nothing and leaves its labels as they are.
pub fn rule_actions(
    policy: &ReviewTriggerPolicy,
    facts: &ChangeFacts,
    eligible: &[EligibleReview],
) -> RuleActions {
    let mut actions = RuleActions::default();
    if !policy.enabled {
        return actions;
    }
    let required: BTreeSet<&str> = eligible
        .iter()
        .map(|review| review.review_type.as_str())
        .collect();
    let guarded: Vec<&str> = match &facts.change {
        Some(change) => AUTO_WAIVE_GUARDED_SIGNALS
            .iter()
            .copied()
            .filter(|name| change.signals.is_set(name) == Some(true))
            .collect(),
        None => Vec::new(),
    };
    // A crossed boundary, exempted or not, and one that could not be measured,
    // never enables an automatic waiver: crossing is a reason for more review.
    let boundary_guard = facts
        .change
        .as_ref()
        .and_then(|change| change.boundary.as_ref())
        .filter(|boundary| boundary.status != crate::BoundaryStatus::Allowed)
        .map(|boundary| boundary.status.as_str());
    let mut seen_waive: BTreeSet<String> = BTreeSet::new();
    let mut seen_label: BTreeSet<String> = BTreeSet::new();
    for (index, rule) in policy.rule.iter().enumerate() {
        let matched = rule.matches(facts);
        if matched == RuleMatch::No {
            continue;
        }
        let name = rule.label(index);
        for label in &rule.labels {
            let wanted = RuleLabel {
                label: label.clone(),
                rule: name.clone(),
            };
            if matched == RuleMatch::Unknown {
                actions.undetermined_labels.push(wanted);
            } else if seen_label.insert(label.clone()) {
                actions.labels.push(wanted);
            }
        }
        for review_type in &rule.waive {
            if !seen_waive.insert(review_type.clone()) {
                continue;
            }
            let refuse = |why: String| RefusedWaiver {
                review_type: review_type.clone(),
                rule: name.clone(),
                why,
            };
            let Some(change) = &facts.change else {
                actions
                    .refused_waivers
                    .push(refuse("the change was not measured".into()));
                continue;
            };
            // Revalidated here, not only at load: a policy built any other way
            // must not waive through a wildcard or a guarded-signal rule.
            if let Err(reason) = rule.validate_classification_terms() {
                actions
                    .refused_waivers
                    .push(refuse(format!("the rule is invalid: {reason}")));
                continue;
            }
            if !change.signals.unknown.is_empty() {
                actions.refused_waivers.push(refuse(format!(
                    "{} could not be determined, and the broker never waives on an \
                     undetermined input",
                    change.signals.unknown.join(", ")
                )));
                continue;
            }
            if matched != RuleMatch::Yes {
                actions.refused_waivers.push(refuse(format!(
                    "whether the rule matches was not determined; not read: {}",
                    facts.unread()
                )));
                continue;
            }
            if !guarded.is_empty() {
                actions.refused_waivers.push(refuse(format!(
                    "the change carries {}, which the broker never auto-waives",
                    guarded.join(", ")
                )));
                continue;
            }
            if let Some(status) = boundary_guard {
                actions.refused_waivers.push(refuse(format!(
                    "the change's [review.boundaries] finding is `{status}`, and a crossed \
                     boundary never enables an automatic waiver"
                )));
                continue;
            }
            if required.contains(review_type.as_str()) {
                actions.refused_waivers.push(refuse(format!(
                    "another rule or a declaration requires a {review_type} review; require \
                     beats waive"
                )));
                continue;
            }
            actions.waivers.push(PlannedWaiver {
                review_type: review_type.clone(),
                rule: name.clone(),
                reason: format!(
                    "auto-waived by rule `{name}`: {} change, {} files, {} changed lines, risk {}",
                    change.tier.as_str(),
                    change.size.files_changed,
                    change.size.churn,
                    change.risk
                ),
            });
        }
    }
    // A label another rule certainly wants is not in doubt.
    actions
        .undetermined_labels
        .retain(|wanted| !seen_label.contains(&wanted.label));
    actions
}
