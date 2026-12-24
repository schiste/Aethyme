//! Inspection of the tracked snapshot.

use super::ScorecardEngine;
use crate::detectors::{Detector, all_detectors};
use crate::model::{InspectionDetectorResult, QualityInspection, Severity};
use crate::snapshot::{GeneratedFiles, TrackedSnapshot};
use std::time::Instant;

impl ScorecardEngine {
    /// Inspect only tracked, relevant repository files. Unlike the legacy
    /// scorecard, this surface records detector applicability and does not
    /// interpret quality findings as operational readiness blockers.
    pub fn inspect_tracked(
        &self,
        detectors: Option<&[String]>,
    ) -> Result<QualityInspection, String> {
        self.inspect_tracked_with(detectors, GeneratedFiles::Exclude)
    }

    /// `inspect_tracked`, choosing whether generated files are inspected.
    pub fn inspect_tracked_with(
        &self,
        detectors: Option<&[String]>,
        generated: GeneratedFiles,
    ) -> Result<QualityInspection, String> {
        let start = Instant::now();
        let snapshot = TrackedSnapshot::materialize_with(&self.repo_path, generated)?;
        let to_run: Vec<Box<dyn Detector>> = match detectors {
            None => all_detectors(),
            Some(names) => all_detectors()
                .into_iter()
                .filter(|detector| names.iter().any(|name| name == detector.name()))
                .collect(),
        };

        let mut findings = Vec::new();
        let mut detector_results = Vec::new();
        for detector in to_run {
            let applicability = detector.applicability(snapshot.root());
            let det_start = Instant::now();
            let detector_findings = if applicability.is_applicable() {
                detector.inspect(snapshot.root())
            } else {
                Vec::new()
            };
            findings.extend(detector_findings.iter().cloned());
            detector_results.push(InspectionDetectorResult {
                detector_name: detector.name().to_string(),
                description: detector.description().to_string(),
                applicability,
                findings: detector_findings,
                execution_time_ms: det_start.elapsed().as_secs_f64() * 1000.0,
                error: None,
            });
        }

        let high_count = findings
            .iter()
            .filter(|finding| finding.severity == Severity::Blocker)
            .count();
        let medium_count = findings
            .iter()
            .filter(|finding| finding.severity == Severity::Warning)
            .count();
        let low_count = findings
            .iter()
            .filter(|finding| finding.severity == Severity::Info)
            .count();

        Ok(QualityInspection {
            repository_path: snapshot.source_root().display().to_string(),
            tracked_file_count: snapshot.tracked_file_count,
            relevant_file_count: snapshot.relevant_file_count,
            excluded_vendored_count: snapshot.excluded_vendored_count,
            excluded_generated_count: snapshot.excluded_generated_count,
            excluded_non_regular_count: snapshot.excluded_non_regular_count,
            total_findings: findings.len(),
            high_count,
            medium_count,
            low_count,
            findings,
            detector_results,
            total_scan_time_ms: start.elapsed().as_secs_f64() * 1000.0,
        })
    }
}
