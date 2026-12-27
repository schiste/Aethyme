//! Planning the actions that bring a pull request up to date.

use super::*;

/// Everything to do to bring one pull request in line with the record.
///
/// Empty when there is nothing to change, which is the steady state: running
/// this on every tick of an unchanged pull request must cost zero writes.
pub fn project(
    policy: &PrProjectionPolicy,
    projection: &ReviewProjection,
    facts: &PrProjectionFacts,
) -> Vec<PrProjectionAction> {
    if !policy.enabled {
        return Vec::new();
    }
    let mut actions = Vec::new();

    if policy.comment {
        let rendered = render_comment(projection);
        let body = match (&projection.quality_report, &facts.owned_comment) {
            (Some(report), _) => crate::merge_quality_report_section(Some(&rendered), report),
            (None, Some(existing)) => {
                crate::preserve_quality_report_section(&rendered, &existing.body)
            }
            (None, None) => rendered,
        };
        match &facts.owned_comment {
            // Byte-identical is the common case and must not produce a write:
            // an edit posts a "edited" event that people receive as activity.
            Some(existing) if existing.body.trim() == body.trim() => {}
            Some(existing) => actions.push(PrProjectionAction::UpdateComment {
                comment_id: existing.id,
                body,
            }),
            None => actions.push(PrProjectionAction::CreateComment { body }),
        }
    }

    let desired = desired_labels(policy, projection);
    let current: BTreeSet<&str> = facts.current_labels.iter().map(String::as_str).collect();

    if policy.create_missing_labels {
        for (name, (kind, value)) in &desired {
            if !facts.repository_labels.contains(name) {
                actions.push(PrProjectionAction::CreateLabel {
                    name: name.clone(),
                    color: label_color(kind, value).to_string(),
                    description: label_description(kind, value),
                });
            }
        }
    }

    let to_add: Vec<String> = desired
        .keys()
        .filter(|name| !current.contains(name.as_str()))
        // A label we cannot create and the repository does not have would make
        // `gh pr edit` fail for the whole set, taking the applicable labels with
        // it. Drop it instead and let the rest land.
        .filter(|name| policy.create_missing_labels || facts.repository_labels.contains(*name))
        .cloned()
        .collect();
    if !to_add.is_empty() {
        actions.push(PrProjectionAction::AddLabels { names: to_add });
    }

    // Only ours, only under our prefix, never a reserved one.
    let to_remove: Vec<String> = facts
        .current_labels
        .iter()
        .filter(|name| policy.owns(name))
        .filter(|name| !desired.contains_key(*name))
        .cloned()
        .collect();
    if !to_remove.is_empty() {
        actions.push(PrProjectionAction::RemoveLabels { names: to_remove });
    }

    actions
}
