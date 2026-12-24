//! Checking a retained selection.

use super::*;

pub(crate) fn validate_retained_selection(
    store: &CollaborationStore,
    baseline: RetainedSnapshot,
    catalog: Vec<ContributionSpec>,
    deliveries: Vec<String>,
) -> Result<RetainedSelection, ComposeError> {
    let request = CompositionRequest {
        baseline: baseline.commit.clone(),
        accepted: vec![],
        catalog,
        deliveries,
        budget: CompositionBudget {
            max_contributions: 1024,
            ..CompositionBudget::default()
        },
    };
    let baseline = Baseline {
        retained: baseline,
        accepted: vec![],
    };
    Ok(
        match plan(
            store,
            &request,
            &baseline,
            &request.deliveries,
            &mut BudgetUsage::default(),
        )? {
            Ok(plan) => Ok(plan.coupled),
            Err(Refused(reason, detail)) => Err((reason, detail)),
        },
    )
}
