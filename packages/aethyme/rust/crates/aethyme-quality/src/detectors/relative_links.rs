//! Detector for absolute paths that should be relative (port of
//! `src/scorecard/detectors/relative_links.py`).

use crate::model::Finding;
#[cfg(test)]
use crate::model::Severity;
#[cfg(test)]
use std::ops::Range;
use std::path::Path;

mod line_patterns;
mod link_patterns;
mod markdown;
mod matching;
mod scan;
use line_patterns::patterns;
use link_patterns::{
    markdown_autolink_pattern, markdown_html_link_pattern, markdown_link_pattern,
    markdown_reference_pattern,
};
use markdown::{inline_code_ranges, markdown_line_is_example};
use matching::{comment_mentions, is_temp_path, markdown_destination_ranges};

pub struct RelativeLinksDetector;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetectionMode {
    Legacy,
    QualityInspection,
}

const EXTENSIONS: [&str; 9] = [
    ".md", ".py", ".ts", ".tsx", ".jsx", ".js", ".json", ".yaml", ".yml",
];

impl super::Detector for RelativeLinksDetector {
    fn name(&self) -> &'static str {
        "relative-links"
    }

    fn description(&self) -> &'static str {
        "Checks for absolute file paths that should use relative links"
    }

    fn applicability(&self, repo_path: &Path) -> super::DetectorApplicability {
        super::applies_to_extensions(repo_path, &EXTENSIONS, "portable text or source files")
    }

    fn detect(&self, repo_path: &Path) -> Vec<Finding> {
        self.detect_with_mode(repo_path, DetectionMode::Legacy)
    }

    fn inspect(&self, repo_path: &Path) -> Vec<Finding> {
        self.detect_with_mode(repo_path, DetectionMode::QualityInspection)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Detector;
    use super::*;
    use crate::testsupport::{build_good_scorecard_repo, build_problematic_scorecard_repo, tmpdir};

    #[test]
    fn comment_matching_is_literal_and_line_local() {
        let path = "/home/a+b[1]";
        assert!(comment_mentions("é # /home/a+b[1]", path));
        assert!(comment_mentions("/home/a+b[1] // /home/a+b[1]", path));
        assert!(comment_mentions(r"// C:\Users\me", r"C:\Users\me"));
        assert!(!comment_mentions("/home/a+b[1] # /home/ab1", path));
        assert!(!comment_mentions("//home/a+b[1]", path));
    }

    // Translated from tests/scorecard/test_detectors.py::TestRelativeLinksDetector.

    #[test]
    fn detects_absolute_paths() {
        let tmp = tmpdir("rellinks-bad");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = RelativeLinksDetector.detect(&repo);
        assert!(!findings.is_empty());
        assert!(findings.iter().any(|f| f.severity == Severity::Warning));
        assert!(
            findings
                .iter()
                .any(|f| f.message.to_lowercase().contains("absolute"))
        );
    }

    #[test]
    fn relative_links_ok() {
        let tmp = tmpdir("rellinks-good");
        let repo = build_good_scorecard_repo(&tmp);
        assert!(RelativeLinksDetector.detect(&repo).is_empty());
    }

    #[test]
    fn exact_findings_and_comment_skip() {
        let tmp = tmpdir("rellinks-shape");
        let repo = build_problematic_scorecard_repo(&tmp);
        let findings = RelativeLinksDetector.detect(&repo);
        // README.md line 3 (/Users/...) and line 4 (C:\...).
        assert_eq!(findings.len(), 2);
        assert_eq!(
            findings[0].message,
            "Absolute macOS home path should use relative path"
        );
        assert_eq!(findings[0].line_number, Some(3));
        assert_eq!(
            findings[1].message,
            "Absolute Windows path should use relative path"
        );
        assert_eq!(findings[1].line_number, Some(4));

        // Comment-referenced paths are skipped.
        let repo2 = tmp.join("c");
        std::fs::create_dir_all(&repo2).unwrap();
        std::fs::write(
            repo2.join("code.py"),
            "x = 1  # see /home/user/example\nurl = \"https://x.io/var/data\"\n",
        )
        .unwrap();
        assert!(RelativeLinksDetector.detect(&repo2).is_empty());
    }

    #[test]
    fn inspection_ignores_markdown_examples_and_flags_real_link_destinations() {
        let tmp = tmpdir("rellinks-inspection-markdown");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("README.md"),
            concat!(
                "Example checkout: /Users/example/repo\n",
                "Run `cd /tmp/example` to follow the walkthrough.\n",
                "`[example](/Users/example/not-a-link.md)`\n",
                "```json\n",
                "{\"root\": \"/home/example/repo\"}\n",
                "```\n",
                "    CACHE=/var/tmp/example\n",
                "[local notes](/Users/alice/notes.md)\n",
                "<file:///home/alice/reference.md>\n",
                "[reference]: /var/lib/alice/reference.md\n",
                "<a href=\"C:\\Users\\alice\\notes.md\">notes</a>\n",
                "[remote](https://example.test/Users/alice/reference.md)\n",
            ),
        )
        .unwrap();

        let legacy = RelativeLinksDetector.detect(&repo);
        assert_eq!(legacy.len(), 9);

        let findings = RelativeLinksDetector.inspect(&repo);
        assert_eq!(findings.len(), 4);
        assert_eq!(findings[0].line_number, Some(8));
        assert_eq!(findings[1].line_number, Some(9));
        assert_eq!(findings[2].line_number, Some(10));
        assert_eq!(findings[3].line_number, Some(11));
    }

    #[test]
    fn inspection_keeps_actionable_source_and_configuration_paths() {
        let tmp = tmpdir("rellinks-inspection-source");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("settings.py"),
            "CACHE_ROOT = \"/var/lib/example/cache\"\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("config.json"),
            "{\"root\": \"/Users/alice/app\"}\n",
        )
        .unwrap();

        let findings = RelativeLinksDetector.inspect(&repo);
        assert_eq!(findings.len(), 2);
        // Detectors emit in filesystem-walk order; `rendered_findings` in
        // quality_cli is the one place that promises an order. Asserting the
        // walk order here read as alphabetical only because APFS returns
        // sorted `readdir` entries -- ext4 does not, so this passed on every
        // developer machine and failed on every Linux CI run.
        let mut paths: Vec<&str> = findings.iter().map(|f| f.file_path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["config.json", "settings.py"]);
    }

    #[test]
    fn inspection_skips_temp_directory_paths_but_not_other_system_paths() {
        let tmp = tmpdir("rellinks-inspection-temp");
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("test_paths.py"),
            concat!(
                "SOCKETS = Path(\"/tmp/example-sockets\")\n",
                "REPO = \"/private/tmp/example/repo\"\n",
                "SCRATCH = \"/var/tmp/example\"\n",
                "USER_TMP = \"/var/folders/xy/T/example\"\n",
                "NOTE = \"\u{2019}/tmp/after-a-curly-quote\"\n",
                "STATE = \"/var/lib/example/state\"\n",
                "HOME_TMP = \"/Users/alice/tmp/notes\"\n",
            ),
        )
        .unwrap();

        // The legacy scorecard keeps its historical behaviour.
        assert_eq!(RelativeLinksDetector.detect(&repo).len(), 9);

        let mut lines: Vec<_> = RelativeLinksDetector
            .inspect(&repo)
            .iter()
            .map(|finding| (finding.line_number, finding.message.clone()))
            .collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                (
                    Some(6),
                    "Absolute System path should use relative path".to_string()
                ),
                (
                    Some(7),
                    "Absolute Temp path should use relative path".to_string()
                ),
                (
                    Some(7),
                    "Absolute macOS home path should use relative path".to_string()
                ),
            ]
        );
    }

    #[test]
    fn backtick_runs_of_another_length_do_not_close_a_code_span() {
        assert_eq!(inline_code_ranges("`a ``b` c"), vec![0..7]);
        assert_eq!(
            inline_code_ranges("text ``never closed` x"),
            Vec::<Range<usize>>::new()
        );
    }
}
