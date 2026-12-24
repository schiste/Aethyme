//! The sink that routes outcomes through outcome rules.

use super::{BUDGET_OUTCOME_SOURCE, OutcomeSink, RuleSink, outcome_key};

impl OutcomeSink for RuleSink<'_> {
    fn fingerprint(&self, _repository: &str, metric: &str) -> String {
        crate::outcome_fingerprint(BUDGET_OUTCOME_SOURCE, Some(&outcome_key(metric)))
    }
    fn upsert(
        &mut self,
        metric: &str,
        _fingerprint: &str,
        title: &str,
        body: &str,
        _labels: &[String],
    ) -> Result<String, String> {
        self.report(metric, true, title, body)
    }
    fn resolve(&mut self, metric: &str, _fingerprint: &str, body: &str) -> Result<String, String> {
        self.report(metric, false, "", body)
    }
}
