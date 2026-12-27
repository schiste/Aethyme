//! A recommendation as an advisory.

use super::*;

impl MaintainerRecommendation {
    pub fn to_new_advisory(&self) -> crate::NewAdvisory {
        let mut evidence = vec![
            evidence("recommendation_kind", self.kind.as_str()),
            evidence(
                "confidence",
                serde_json::to_value(self.confidence)
                    .expect("recommendation confidence serializes")
                    .as_str()
                    .expect("recommendation confidence is a string"),
            ),
            evidence(
                "recommendation_sample_count",
                &self.sample_count.to_string(),
            ),
            evidence("remediation", &self.remediation),
        ];
        evidence.extend(self.evidence.clone());
        crate::NewAdvisory {
            identity: self.identity.clone(),
            audience: self.audience,
            producer: self.producer,
            session_id: None,
            severity: self.severity,
            queue_entry_id: None,
            integration_sha: None,
            paths: self.paths.clone(),
            evidence,
        }
    }
}
