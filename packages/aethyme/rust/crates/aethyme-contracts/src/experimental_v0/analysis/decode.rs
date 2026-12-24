//! Reading an analysis result record.

use super::*;

impl AnalysisEnvelope {
    /// Decode and check an analysis result record.
    pub fn from_record(input: &[u8]) -> Result<Self, AnalysisError> {
        let record = Record::decode(input, &[&ANALYSIS_RESULT_SCHEMA])?;
        let text = |name: &str| match record.get(name) {
            Some(Value::String(text)) => Some(text.clone()),
            _ => None,
        };
        let operation_text = text("operation").unwrap_or_default();
        let operation =
            Operation::parse(&operation_text).ok_or(AnalysisError::UnsupportedOperation {
                operation: operation_text,
            })?;
        if text("authority").as_deref() != Some(ADVISORY_AUTHORITY) {
            return Err(AnalysisError::NotAdvisory);
        }
        let subject = read_subject("subject", record.get("subject"))?;
        let base_subject = record
            .get("base_subject")
            .map(|value| read_subject("base_subject", Some(value)))
            .transpose()?;
        if operation.is_comparison() != base_subject.is_some() {
            return Err(AnalysisError::BaseSubjectMismatch);
        }
        let profile = read_profile(record.get("profile"))?;
        let state = |name: &str| match record.state(name) {
            StateReading::Known(value) => Some(value),
            StateReading::Unknown | StateReading::Unrecognized(_) => None,
        };
        let outcome = match state("outcome") {
            Some("available") => Outcome::Available,
            Some("unavailable") => Outcome::Unavailable,
            Some("incompatible") => Outcome::Incompatible,
            _ => Outcome::Unknown,
        };
        let freshness = match state("freshness") {
            Some("exact") => Freshness::Exact,
            Some("stale") => Freshness::Stale,
            _ => Freshness::Unknown,
        };
        let coverage = match state("coverage") {
            Some("complete_within_profile") => Coverage::CompleteWithinProfile,
            Some("partial") => Coverage::Partial,
            _ => Coverage::Unknown,
        };
        let limits = match state("limits") {
            Some("within_limits") => Limits::WithinLimits,
            Some("truncated") => Limits::Truncated,
            _ => Limits::Unknown,
        };
        let result = record.get("result").cloned();
        if result.is_some() && outcome != Outcome::Available {
            return Err(AnalysisError::ResultWithoutOutcome);
        }
        let gaps = match record.get("gaps") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Value::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(Self {
            operation,
            subject,
            base_subject,
            profile,
            outcome,
            freshness,
            coverage,
            limits,
            reason: text("reason"),
            gaps,
            heuristic_confidence: text("heuristic_confidence"),
            provenance: record.get("provenance").cloned(),
            limit_detail: record.get("limit_detail").cloned(),
            result,
        })
    }
}
