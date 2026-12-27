//! Detector for undocumented API routes (port of
//! `src/scorecard/detectors/route_coverage.py`).

use crate::model::Finding;
#[cfg(test)]
use crate::model::Severity;
use std::path::Path;

mod documentation;
mod patterns;
mod routes;
use patterns::patterns;
use routes::RouteDefinition;

pub struct RouteCoverageDetector;

impl super::Detector for RouteCoverageDetector {
    fn name(&self) -> &'static str {
        "route-coverage"
    }

    fn description(&self) -> &'static str {
        "Checks for undocumented API routes and endpoints"
    }

    fn applicability(&self, repo_path: &Path) -> super::DetectorApplicability {
        super::applies_to_content(
            repo_path,
            &[".py", ".js", ".ts"],
            &[
                "@router.",
                "@app.route(",
                "router.get(",
                "router.post(",
                "app.get(",
                "app.post(",
            ],
            "supported HTTP route declarations",
        )
    }

    fn detect(&self, repo_path: &Path) -> Vec<Finding> {
        let routes = self.find_routes(repo_path);
        self.check_route_documentation(repo_path, &routes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Detector;
    use super::*;
    use crate::testsupport::{build_good_scorecard_repo, build_problematic_scorecard_repo, tmpdir};

    // Translated from tests/scorecard/test_detectors.py::TestRouteCoverageDetector.

    #[test]
    fn detects_undocumented_routes() {
        let tmp = tmpdir("routes-bad");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = RouteCoverageDetector.detect(&repo);
        assert!(!findings.is_empty());
        assert!(findings.iter().any(|f| f.severity == Severity::Warning));
        assert!(
            findings
                .iter()
                .any(|f| f.message.to_lowercase().contains("undocumented"))
        );
    }

    #[test]
    fn documented_routes_are_silent() {
        let tmp = tmpdir("routes-good");
        let repo = build_good_scorecard_repo(&tmp);
        assert!(RouteCoverageDetector.detect(&repo).is_empty());
    }

    #[test]
    fn exact_shape_flask_methods_and_express() {
        let tmp = tmpdir("routes-shape");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = RouteCoverageDetector.detect(&repo);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].message, "Undocumented API route: POST /users");
        assert_eq!(findings[0].file_path, "src/api/routes.py");
        assert_eq!(findings[0].line_number, Some(10));
        assert_eq!(findings[0].evidence, None);

        // Flask multi-method + express, all undocumented.
        let repo2 = tmp.join("r2");
        std::fs::create_dir_all(&repo2).unwrap();
        std::fs::write(
            repo2.join("app.py"),
            "@app.route(\"/legacy\", methods=[\"GET\", \"POST\"])\ndef legacy():\n    return 1\n\n\n\n",
        )
        .unwrap();
        std::fs::write(
            repo2.join("server.js"),
            "app.delete(\"/items/:id\", handler);\nmore();\nmore();\nmore();\n",
        )
        .unwrap();
        let mut messages: Vec<String> = RouteCoverageDetector
            .detect(&repo2)
            .into_iter()
            .map(|f| f.message)
            .collect();
        messages.sort();
        assert_eq!(
            messages,
            vec![
                "Undocumented API route: DELETE /items/:id".to_string(),
                "Undocumented API route: GET /legacy".to_string(),
                "Undocumented API route: POST /legacy".to_string(),
            ]
        );
    }

    #[test]
    fn a_docstring_after_the_decorator_documents_the_route() {
        let repo = tmpdir("routes-docstring-below");
        std::fs::write(
            repo.join("routes.py"),
            "@router.get(\"/a\")\ndef a():\n    \"\"\"Return a.\"\"\"\n    return 1\n\n\n\n\n\n\n\n\n\n@router.get(\"/b\")\ndef b():\n    return 2\n\n\n\n\n\n",
        )
        .unwrap();
        let findings = RouteCoverageDetector.detect(&repo);
        // Only the second route, which has no docstring, is reported.
        assert_eq!(findings.len(), 1, "{findings:?}");
    }
}
