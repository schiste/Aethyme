//! Reading an admission deadline.

use super::*;

impl AdmissionDeadline {
    pub(super) fn budget_label(&self) -> String {
        self.budget
            .map(|budget| humanize_duration(budget.as_secs()))
            .unwrap_or_else(|| "unbounded".into())
    }

    pub(super) fn remaining(&self) -> Option<std::time::Duration> {
        self.at
            .map(|at| at.saturating_duration_since(std::time::Instant::now()))
    }

    pub(super) fn expired(&self) -> bool {
        self.remaining().is_some_and(|left| left.is_zero())
    }
}
