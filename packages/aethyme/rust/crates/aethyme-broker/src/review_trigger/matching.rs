//! Whether a rule matches a change.

use super::*;

impl ReviewTriggerRule {
    /// Whether every condition this rule states is satisfied.
    ///
    /// Conditions are AND-ed across kinds and OR-ed within one kind: a rule
    /// naming both `paths` and `surfaces` wants a path match *and* a surface
    /// match. That reading makes a rule narrower as an operator adds to it,
    /// which is the direction people expect when they are trying to stop a rule
    /// firing too often.
    pub(crate) fn matches(&self, facts: &ChangeFacts) -> bool {
        if !self.on.is_empty() && !facts.trigger.is_some_and(|t| self.on.contains(&t)) {
            return false;
        }
        if !self.paths.is_empty()
            && !self
                .paths
                .iter()
                .any(|pattern| facts.paths.iter().any(|path| path_matches(pattern, path)))
        {
            return false;
        }
        if !self.surfaces.is_empty()
            && !self.surfaces.iter().any(|surface| {
                facts
                    .classification
                    .surfaces
                    .contains(&surface.to_ascii_lowercase())
            })
        {
            return false;
        }
        if !self.areas.is_empty()
            && !self.areas.iter().any(|area| {
                facts
                    .classification
                    .areas
                    .contains(&area.to_ascii_lowercase())
            })
        {
            return false;
        }
        if let Some(minimum) = &self.min_risk {
            let declared = facts.classification.risk.as_deref().unwrap_or("none");
            if risk_rank(declared) < risk_rank(minimum) {
                return false;
            }
        }
        if self
            .from_fork
            .is_some_and(|required| required != facts.from_fork)
        {
            return false;
        }
        if self
            .first_time_contributor
            .is_some_and(|required| required != facts.first_time_contributor)
        {
            return false;
        }
        if self
            .authored_by_model
            .is_some_and(|required| required != facts.authored_by_model.is_some())
        {
            return false;
        }
        if !self.models.is_empty() {
            let declared = facts
                .authored_by_model
                .as_deref()
                .map(str::to_ascii_lowercase);
            let Some(declared) = declared else {
                return false;
            };
            if !self
                .models
                .iter()
                .any(|model| model.to_ascii_lowercase() == declared)
            {
                return false;
            }
        }
        self.matches_classification(facts.change.as_ref())
    }

    fn has_classification_terms(&self) -> bool {
        self.min_tier.is_some()
            || self.max_tier.is_some()
            || self.min_files.is_some()
            || self.max_files.is_some()
            || self.min_churn.is_some()
            || self.max_churn.is_some()
            || !self.signals.is_empty()
            || !self.none_of_signals.is_empty()
            || !self.groups_any.is_empty()
            || !self.groups_all.is_empty()
    }

    /// The #584 conditions. A rule that states any of them never matches an
    /// unmeasured change: a condition nobody could evaluate is not satisfied.
    fn matches_classification(&self, change: Option<&crate::ChangeClassification>) -> bool {
        if !self.has_classification_terms() {
            return true;
        }
        let Some(change) = change else {
            return false;
        };
        let tier = change.tier;
        let tier_at_least = |name: &Option<String>| {
            name.as_deref()
                .and_then(crate::SizeTier::parse)
                .is_none_or(|minimum| tier >= minimum)
        };
        let tier_at_most = |name: &Option<String>| {
            name.as_deref()
                .and_then(crate::SizeTier::parse)
                .is_none_or(|maximum| tier <= maximum)
        };
        let size = &change.size;
        tier_at_least(&self.min_tier)
            && tier_at_most(&self.max_tier)
            && self.min_files.is_none_or(|n| size.files_changed >= n)
            && self.max_files.is_none_or(|n| size.files_changed <= n)
            && self.min_churn.is_none_or(|n| size.churn >= n)
            && self.max_churn.is_none_or(|n| size.churn <= n)
            && self
                .signals
                .iter()
                .all(|name| change.signals.is_set(name) == Some(true))
            && self
                .none_of_signals
                .iter()
                .all(|name| change.signals.is_set(name) == Some(false))
            && self.matches_groups(change)
    }

    /// `groups_any` and `groups_all` against the measured boundary finding. An
    /// unmeasured finding (no boundaries configured, or a file list that was
    /// incomplete) satisfies neither: a condition nobody could evaluate is not
    /// satisfied.
    fn matches_groups(&self, change: &crate::ChangeClassification) -> bool {
        if self.groups_any.is_empty() && self.groups_all.is_empty() {
            return true;
        }
        let Some(boundary) = &change.boundary else {
            return false;
        };
        if boundary.status == crate::BoundaryStatus::Unknown {
            return false;
        }
        let touched = |name: &String| boundary.groups_touched.contains(name);
        (self.groups_any.is_empty() || self.groups_any.iter().any(touched))
            && self.groups_all.iter().all(touched)
    }
}
