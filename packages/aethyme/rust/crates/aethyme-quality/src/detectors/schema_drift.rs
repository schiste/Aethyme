//! Detector for schema/type drift (port of
//! `src/scorecard/detectors/schema_drift.py`).
//!
//! Serde-replacement design note (plan item 3): the Python detector
//! never introspected live pydantic classes — it regex-matched
//! `class X(BaseModel):` source text — so the "reflects over pydantic
//! constructs" surface is purely textual and ports as regex state
//! machinery, no serde schema modeling required. The
//! `_find_schema_files`/`_extract_schemas` pass fed only the stubbed
//! `_check_api_schema_consistency` (returns `[]`), so it is dropped
//! here with no observable difference; a real cross-language schema
//! comparison is V2 material.

use crate::model::Finding;
#[cfg(test)]
use crate::model::Severity;
use std::path::Path;

mod patterns;
mod pydantic;
mod typescript;
use patterns::{glob_name_matches, patterns};

pub struct SchemaDriftDetector;

impl super::Detector for SchemaDriftDetector {
    fn name(&self) -> &'static str {
        "schema-drift"
    }

    fn description(&self) -> &'static str {
        "Checks for schema and type definition mismatches"
    }

    fn applicability(&self, repo_path: &Path) -> super::DetectorApplicability {
        super::applies_to_content(
            repo_path,
            &[".py", ".ts", ".tsx"],
            &["(BaseModel)", "interface "],
            "Pydantic models or TypeScript interfaces",
        )
    }

    fn detect(&self, repo_path: &Path) -> Vec<Finding> {
        let mut findings = Vec::new();
        findings.extend(self.check_pydantic_models(repo_path));
        findings.extend(self.check_typescript_interfaces(repo_path));
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::super::Detector;
    use super::*;
    use crate::testsupport::{build_good_scorecard_repo, build_problematic_scorecard_repo, tmpdir};

    // Translated from tests/scorecard/test_detectors.py::TestSchemaDriftDetector.

    #[test]
    fn detects_any_types() {
        let tmp = tmpdir("schema-bad");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = SchemaDriftDetector.detect(&repo);
        assert!(!findings.is_empty());
        assert!(
            findings
                .iter()
                .any(|f| f.message.to_lowercase().contains("any"))
        );
    }

    #[test]
    fn proper_types() {
        let tmp = tmpdir("schema-good");
        let repo = build_good_scorecard_repo(&tmp);
        let findings = SchemaDriftDetector.detect(&repo);
        assert!(findings.iter().all(|f| f.severity != Severity::Blocker));
    }

    #[test]
    fn pydantic_state_machine_quirks() {
        let tmp = tmpdir("schema-quirks");
        let repo = tmp.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("models.py"),
            concat!(
                "from pydantic import BaseModel\n\n",
                // Fields, no validator, closed by a top-level line: EMITS.
                "class Alpha(BaseModel):\n    name: str\n\nEND = 1\n",
                // Fields + validator: silent.
                "class Beta(BaseModel):\n    value: int\n\n    @field_validator(\"value\")\n    def v(cls, v):\n        return v\n\nEND2 = 2\n",
                // Model directly followed by another model: the first
                // one never emits (quirk).
                "class Gamma(BaseModel):\n    x: int\n",
                "class Delta(BaseModel):\n    y: int\n",
                // Delta is open at EOF: never emits (quirk).
            ),
        )
        .unwrap();
        let findings = SchemaDriftDetector.detect(&repo);
        assert_eq!(findings.len(), 1);
        let f = &findings[0];
        assert_eq!(f.message, "Pydantic model 'Alpha' has no validators");
        assert_eq!(f.line_number, Some(3));
        assert_eq!(f.severity, Severity::Info);
    }

    #[test]
    fn ts_any_requires_interface_above_first_occurrence() {
        let tmp = tmpdir("schema-ts");
        let repo = tmp.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        // 'any' BEFORE the interface: content.find(line) slices before
        // 'interface' → silent.
        std::fs::write(
            repo.join("pre.ts"),
            "const x: any = 1;\ninterface Later {\n  a: string;\n}\n",
        )
        .unwrap();
        // 'any' after an interface: finding, evidence unstripped-length.
        std::fs::write(repo.join("post.ts"), "interface Thing {\n  data: any;\n}\n").unwrap();
        let findings = SchemaDriftDetector.detect(&repo);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].file_path, "post.ts");
        assert_eq!(findings[0].line_number, Some(2));
        assert_eq!(findings[0].evidence.as_deref(), Some("data: any;"));
    }
}
