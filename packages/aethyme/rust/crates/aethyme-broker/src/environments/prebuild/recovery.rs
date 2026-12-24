//! Recovering interrupted runs.

use super::{OutcomeReporter, PrebuildState};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::spec::PrebuildSpec;

pub(super) fn recover(
    state: &mut PrebuildState,
    spec: &PrebuildSpec,
    tip: &str,
    digest: &str,
    reporter: &mut dyn OutcomeReporter,
) -> serde_json::Value {
    let outcome = reporter.report(&crate::OutcomeReportRequest {
        source: format!("prebuild:{}", spec.name),
        failed: false,
        key: None,
        commits: None,
        title: None,
        body: Some(format!(
            "The `{}` template for `{}` at `{tip}` (digest `{digest}`) is published again.",
            spec.component, spec.reference
        )),
    });
    if outcome["status"] != "failed" {
        state.failure_reported = false;
    }
    outcome
}

/// Whether any recorded prebuild is waiting for its window: the supervisor
/// stays up for it.
pub fn any_pending(lifecycle: &Lifecycle) -> bool {
    lifecycle
        .store
        .prebuild_states()
        .unwrap_or_default()
        .iter()
        .any(|(.., state)| {
            serde_json::from_str::<PrebuildState>(state).is_ok_and(|state| state.pending())
        })
}
