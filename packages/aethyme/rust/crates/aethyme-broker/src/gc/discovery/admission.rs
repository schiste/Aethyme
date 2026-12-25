//! What makes a sweep due.

use super::*;

/// Every flag the admission guard reads. The guard and the trigger names
/// both come from [`Self::triggers`], and destructuring there is exhaustive,
/// so a flag added here without a trigger name does not compile.
#[derive(Debug, Clone, Copy, Default)]
pub(in super::super) struct AdmissionDue {
    pub(in super::super) pressure_request: bool,
    pub(in super::super) artifact_due: bool,
    pub(in super::super) checkout_cleanup_due: bool,
    pub(in super::super) session_retirement_due: bool,
    pub(in super::super) compact_due: bool,
    pub(in super::super) removal_trigger: Option<CheckoutRemovalTrigger>,
    pub(in super::super) measurement_due: bool,
    pub(in super::super) checkout_retirement_due: bool,
    pub(in super::super) main_checkout_sync_due: bool,
}

impl AdmissionDue {
    /// Names of what made the admission due, for pacing and the worker's row.
    pub(in super::super) fn triggers(self) -> Vec<&'static str> {
        let Self {
            pressure_request,
            artifact_due,
            checkout_cleanup_due,
            session_retirement_due,
            compact_due,
            removal_trigger,
            measurement_due,
            checkout_retirement_due,
            main_checkout_sync_due,
        } = self;
        [
            (pressure_request, "recovery_request"),
            (artifact_due, "cache_backlog"),
            (checkout_cleanup_due, "checkout_cleanup"),
            (session_retirement_due, "session_retirement"),
            (compact_due, "compact"),
            (
                removal_trigger == Some(CheckoutRemovalTrigger::Pressure),
                "capacity_pressure",
            ),
            (
                removal_trigger == Some(CheckoutRemovalTrigger::Steady),
                "steady_removal",
            ),
            (measurement_due, "measurement"),
            (checkout_retirement_due, "retirement_timer"),
            (main_checkout_sync_due, "main_checkout_sync"),
        ]
        .into_iter()
        .filter_map(|(due, name)| due.then_some(name))
        .collect()
    }
}
