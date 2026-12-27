//! Report renderers for the legacy `ai-ready` scorecard.
//!
//! JSON is `serde_json` pretty output over borrowed, field-ordered
//! structs, so keys keep the documented order. Markdown layout is the
//! frozen scorecard layout.

#[cfg(test)]
use crate::model::{Finding, ScorecardReport};

mod json;
mod markdown;
pub use json::format_json;
pub use markdown::format_markdown;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DetectorResult, Severity};

    fn sample_report() -> ScorecardReport {
        let mut report = ScorecardReport::new(
            "abc-123".to_string(),
            "/repo".to_string(),
            None,
            None,
            "2026-07-30T08:13:06.462275+00:00".to_string(),
            "2026-07-30 08:13:06 UTC".to_string(),
        );
        report.add_finding(Finding {
            detector: "generated-files".to_string(),
            severity: Severity::Blocker,
            message: "File marked as generated - manual edits will be overwritten".to_string(),
            file_path: "src/generated/api_client.py".to_string(),
            line_number: None,
            evidence: Some("File contains: @generated".to_string()),
            suggestion: Some(
                "Do not edit generated files. Modify the template/generator instead.".to_string(),
            ),
        });
        report.add_finding(Finding {
            detector: "data-ui-coverage".to_string(),
            severity: Severity::Warning,
            message: "Missing data-ui attribute on button".to_string(),
            file_path: "src/components/BadButton.tsx".to_string(),
            line_number: Some(2),
            evidence: Some("return <button>x</button>;".to_string()),
            suggestion: Some("Add data-ui attribute".to_string()),
        });
        report.detector_results.push(DetectorResult {
            detector_name: "data-ui-coverage".to_string(),
            findings: vec![report.warnings[0].clone()],
            execution_time_ms: 1.5,
            error: None,
        });
        report.calculate_score();
        report.total_scan_time_ms = 8.6;
        report.files_scanned = 5;
        report
    }

    #[test]
    fn json_shape_keeps_documented_layout() {
        let out = format_json(&sample_report());
        assert!(out.starts_with("{\n  \"scan_id\": \"abc-123\","));
        assert!(out.contains("\"repository\": {\n    \"path\": \"/repo\",\n    \"id\": null,\n    \"tenant_id\": null\n  }"));
        assert!(out.contains("\"severity\": \"blocker\""));
        assert!(out.contains("\"line\": 2"));
        assert!(out.contains("\"line\": null"));
        assert!(out.contains("\"execution_time_ms\": 1.5"));
        assert!(!out.ends_with('\n'));
    }

    #[test]
    fn markdown_layout_matches_python() {
        let report = sample_report();
        let out = format_markdown(&report);
        assert!(out.starts_with("# AI-Readiness Scorecard Report\n\n**Scan ID:** `abc-123`\n"));
        assert!(out.contains("## Overall Score: 75/100 ✅\n"));
        assert!(out.contains("- **Scan Time:** 9ms\n"));
        assert!(out.contains("## 🔴 Blockers\n"));
        assert!(out.contains("- **Location:** `src/components/BadButton.tsx:2`\n"));
        assert!(out.contains("| data-ui-coverage | 1 | 2 | ✅ |\n"));
        assert!(
            out.ends_with("👍 **Good** - Address the warnings to improve agent effectiveness.\n")
        );
    }

    #[test]
    fn a_middling_score_reads_as_needs_improvement() {
        let mut report = sample_report();
        report.score = 60;
        let markdown = format_markdown(&report);
        assert!(markdown.contains("⚠️ **Needs Improvement** - Address blockers"));
        assert!(
            markdown.contains("## Overall Score: 60/100 ⚠️"),
            "{markdown}"
        );
    }

    #[test]
    fn info_findings_and_a_failing_score_are_rendered() {
        let mut report = sample_report();
        report.add_finding(Finding {
            detector: "i18n-gaps".to_string(),
            severity: Severity::Info,
            message: "a small thing".to_string(),
            file_path: "a.tsx".to_string(),
            line_number: None,
            evidence: None,
            suggestion: None,
        });
        report.score = 10;
        let markdown = format_markdown(&report);
        assert!(markdown.contains("## 🔵 Info"), "{markdown}");
        assert!(markdown.contains("a small thing"));
        assert!(
            markdown.contains("## Overall Score: 10/100 🚨"),
            "{markdown}"
        );
        assert!(markdown.contains("🚨 **Critical**"));
        assert_eq!(Severity::Info.as_str(), "info");
    }
}
