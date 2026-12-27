//! Detector for permission/ability coverage (port of
//! `src/scorecard/detectors/ability_coverage.py`).

use crate::model::Finding;
#[cfg(test)]
use crate::model::Severity;
use std::path::Path;

mod checks;
mod patterns;
mod routes;
use patterns::patterns;
use routes::ProtectedRoute;

pub struct AbilityCoverageDetector;

impl super::Detector for AbilityCoverageDetector {
    fn name(&self) -> &'static str {
        "ability-coverage"
    }

    fn description(&self) -> &'static str {
        "Checks for missing authorization and permission definitions"
    }

    fn applicability(&self, repo_path: &Path) -> super::DetectorApplicability {
        super::applies_to_content(
            repo_path,
            &[".py"],
            &[
                "Depends(get_current_user)",
                "@require_auth",
                "@login_required",
                "check_permission",
                "require_permission",
                "@permission_required",
            ],
            "supported authorization declarations",
        )
    }

    fn detect(&self, repo_path: &Path) -> Vec<Finding> {
        let routes = self.find_protected_routes(repo_path);
        let mut findings = self.check_permission_definitions(repo_path, &routes);
        findings.extend(self.check_authorization_checks(repo_path));
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::super::Detector;
    use super::*;
    use crate::testsupport::{build_good_scorecard_repo, build_problematic_scorecard_repo, tmpdir};

    // Translated from tests/scorecard/test_detectors.py::TestAbilityCoverageDetector.

    #[test]
    fn detects_missing_permissions() {
        let tmp = tmpdir("ability-bad");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = AbilityCoverageDetector.detect(&repo);
        assert!(!findings.is_empty());
    }

    #[test]
    fn good_repo_checks_pass() {
        let tmp = tmpdir("ability-good");
        let repo = build_good_scorecard_repo(&tmp);
        // permissions.py exists and the route window contains
        // check_permission → no findings at all.
        assert!(AbilityCoverageDetector.detect(&repo).is_empty());
    }

    #[test]
    fn exact_shape_on_problematic_repo() {
        let tmp = tmpdir("ability-shape");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = AbilityCoverageDetector.detect(&repo);
        // Two protected-route hits on the same file (Depends(get_current_user)
        // appears on the decorated def line, @router.post above it), plus
        // the no-central-definitions info finding.
        assert_eq!(findings.len(), 3);
        assert!(findings[..2].iter().all(|f| f.message
            == "Protected route missing explicit permission check"
            && f.severity == Severity::Warning
            && f.file_path == "src/api/routes.py"));
        let info = &findings[2];
        assert_eq!(info.severity, Severity::Info);
        assert_eq!(info.file_path, ".");
        assert_eq!(
            info.message,
            "No centralized permission/ability definitions found"
        );
    }

    #[test]
    fn ability_files_anywhere_suppress_info_finding() {
        let tmp = tmpdir("ability-glob");
        let repo = tmp.join("r");
        // Even under node_modules (no skip filter on the glob).
        let nested = repo.join("node_modules/pkg");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("permissions.py"), "x = 1\n").unwrap();
        assert!(AbilityCoverageDetector.detect(&repo).is_empty());
    }
}
