//! Whether a rule matches a change.

use super::*;

impl ReviewTriggerRule {
    /// Whether every condition this rule states is satisfied, or whether that
    /// turns on something nobody read.
    ///
    /// Conditions are AND-ed across kinds and OR-ed within one kind: a rule
    /// naming both `paths` and `surfaces` wants a path match *and* a surface
    /// match. That reading makes a rule narrower as an operator adds to it,
    /// which is the direction people expect when they are trying to stop a rule
    /// firing too often.
    pub(crate) fn matches(&self, facts: &ChangeFacts) -> RuleMatch {
        if !self.on.is_empty() && !facts.trigger.is_some_and(|t| self.on.contains(&t)) {
            return RuleMatch::No;
        }
        if !self.surfaces.is_empty()
            && !self.surfaces.iter().any(|surface| {
                facts
                    .classification
                    .surfaces
                    .contains(&surface.to_ascii_lowercase())
            })
        {
            return RuleMatch::No;
        }
        if !self.areas.is_empty()
            && !self.areas.iter().any(|area| {
                facts
                    .classification
                    .areas
                    .contains(&area.to_ascii_lowercase())
            })
        {
            return RuleMatch::No;
        }
        if let Some(minimum) = &self.min_risk {
            let declared = facts.classification.risk.as_deref().unwrap_or("none");
            if risk_rank(declared) < risk_rank(minimum) {
                return RuleMatch::No;
            }
        }
        if self
            .authored_by_model
            .is_some_and(|required| required != facts.authored_by_model.is_some())
        {
            return RuleMatch::No;
        }
        if !self.models.is_empty() {
            let declared = facts
                .authored_by_model
                .as_deref()
                .map(str::to_ascii_lowercase);
            let Some(declared) = declared else {
                return RuleMatch::No;
            };
            if !self
                .models
                .iter()
                .any(|model| model.to_ascii_lowercase() == declared)
            {
                return RuleMatch::No;
            }
        }
        let listed = self.paths.is_empty()
            || self
                .paths
                .iter()
                .any(|pattern| facts.paths.iter().any(|path| path_matches(pattern, path)));
        // A path missing from a list known to be short may still be the one.
        let paths = match listed {
            true => RuleMatch::Yes,
            false if facts.paths_complete => RuleMatch::No,
            false => RuleMatch::Unknown,
        };
        paths
            .min(RuleMatch::status(self.from_fork, facts.from_fork))
            .min(RuleMatch::status(
                self.first_time_contributor,
                facts.first_time_contributor,
            ))
            .min(self.matches_classification(facts.change.as_ref(), facts.paths_complete))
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
    /// unmeasured change. A change measured from a file list known to be short
    /// is at least as large as measured, so a minimum it reaches holds and a
    /// maximum it stays under is unknown.
    fn matches_classification(
        &self,
        change: Option<&crate::ChangeClassification>,
        complete: bool,
    ) -> RuleMatch {
        if !self.has_classification_terms() {
            return RuleMatch::Yes;
        }
        let Some(change) = change else {
            return RuleMatch::No;
        };
        let (tier, size) = (change.tier, &change.size);
        let bound = |name: &Option<String>| name.as_deref().and_then(crate::SizeTier::parse);
        let minimums = bound(&self.min_tier).is_none_or(|minimum| tier >= minimum)
            && self.min_files.is_none_or(|n| size.files_changed >= n)
            && self.min_churn.is_none_or(|n| size.churn >= n);
        let maximums = bound(&self.max_tier).is_none_or(|maximum| tier <= maximum)
            && self.max_files.is_none_or(|n| size.files_changed <= n)
            && self.max_churn.is_none_or(|n| size.churn <= n);
        let capped =
            self.max_tier.is_some() || self.max_files.is_some() || self.max_churn.is_some();
        let sized = match (minimums, maximums) {
            (_, false) => RuleMatch::No,
            (true, true) if complete || !capped => RuleMatch::Yes,
            (false, true) if complete => RuleMatch::No,
            _ => RuleMatch::Unknown,
        };
        // An unread signal counts as set for `signals`, and leaves
        // `none_of_signals` open.
        let signals = RuleMatch::known(
            self.signals
                .iter()
                .all(|name| change.signals.is_set(name) == Some(true)),
        );
        let absent = self.none_of_signals.iter().map(|name| {
            if change.signals.unknown.contains(name) {
                RuleMatch::Unknown
            } else {
                RuleMatch::known(change.signals.is_set(name) == Some(false))
            }
        });
        absent
            .chain([sized, signals, self.matches_groups(change)])
            .min()
            .unwrap_or(RuleMatch::Yes)
    }

    /// `groups_any` and `groups_all` against the measured boundary finding.
    /// Without configured boundaries there is nothing to match; a finding made
    /// from an incomplete file list leaves the conditions unknown.
    fn matches_groups(&self, change: &crate::ChangeClassification) -> RuleMatch {
        if self.groups_any.is_empty() && self.groups_all.is_empty() {
            return RuleMatch::Yes;
        }
        let Some(boundary) = &change.boundary else {
            return RuleMatch::No;
        };
        if boundary.status == crate::BoundaryStatus::Unknown {
            return RuleMatch::Unknown;
        }
        let touched = |name: &String| boundary.groups_touched.contains(name);
        RuleMatch::known(
            (self.groups_any.is_empty() || self.groups_any.iter().any(touched))
                && self.groups_all.iter().all(touched),
        )
    }
}
