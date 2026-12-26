use crate::engine::ScorecardEngine;
#[cfg(test)]
use crate::model::{Finding, Severity};
use crate::snapshot::GeneratedFiles;
use std::path::PathBuf;

mod args;
mod json;
mod markdown;
mod ranking;
use args::parse_args;
use json::format_json;
use markdown::format_markdown;
use ranking::{quality_level, rendered_findings};

const DEFAULT_FINDING_LIMIT: usize = 100;

const HELP: &str = "Usage: aethyme quality inspect [OPTIONS]
       aethyme quality code-shape [OPTIONS]

  Run bounded, optional repository-quality analysis.

  The inspect report is advisory. Use `aethyme broker status readiness` for authoritative
  operational readiness.

Options:
  --repo PATH             Git working tree (defaults to current directory)
  -f, --format [json|md]  Output format (default: md)
  -o, --output PATH       Output file (defaults to stdout)
  --detectors TEXT        Comma-separated detector names
  --limit N               Maximum rendered findings (default: 100)
  --full                  Render every finding
  --include-generated     Also inspect files marked generated (by name, by a
                          generated-file header, or `linguist-generated` in
                          .gitattributes); they are skipped by default
  --help                  Show this message and exit.
";

pub fn run(args: &[String]) -> u8 {
    if args.first().map(String::as_str) == Some("code-shape") {
        return crate::code_shape_cli::run(&args[1..]);
    }
    if args.is_empty() || args == ["--help"] {
        print!("{HELP}");
        return 0;
    }
    if args.first().map(String::as_str) != Some("inspect") {
        eprintln!("Error: expected `aethyme quality inspect`");
        return 2;
    }
    let parsed = match parse_args(&args[1..]) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            print!("{HELP}");
            return 0;
        }
        Err(message) => {
            eprintln!("Error: {message}");
            return 2;
        }
    };

    let repo_path = match parsed.repo {
        Some(repo) => PathBuf::from(repo),
        None => match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Error: could not resolve current directory: {error}");
                return 2;
            }
        },
    };
    let engine = match ScorecardEngine::new(&repo_path, None, None) {
        Ok(engine) => engine,
        Err(message) => {
            eprintln!("Error: {message}");
            return 2;
        }
    };
    let generated = if parsed.include_generated {
        GeneratedFiles::Include
    } else {
        GeneratedFiles::Exclude
    };
    let inspection = match engine.inspect_tracked_with(parsed.detectors.as_deref(), generated) {
        Ok(report) => report,
        Err(message) => {
            eprintln!("Error: {message}");
            return 2;
        }
    };
    let rendered = rendered_findings(&inspection, parsed.limit, parsed.full);
    let output = if parsed.format == "json" {
        format_json(&inspection, &rendered, parsed.full)
    } else {
        format_markdown(&inspection, &rendered, parsed.full)
    };
    if let Some(path) = parsed.output {
        if let Err(error) = std::fs::write(&path, output) {
            eprintln!("Error: could not write quality report to {path}: {error}");
            return 2;
        }
    } else {
        println!("{output}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{InspectionDetectorResult, QualityInspection};

    fn finding(index: usize) -> Finding {
        Finding {
            detector: "test".to_string(),
            severity: Severity::Warning,
            message: format!("finding {index}"),
            file_path: format!("src/{index}.rs"),
            line_number: Some(1),
            evidence: None,
            suggestion: None,
        }
    }

    #[test]
    fn bounded_json_preserves_complete_totals() {
        let findings: Vec<_> = (0..12).map(finding).collect();
        let report = QualityInspection {
            repository_path: "/repo".to_string(),
            tracked_file_count: 12,
            relevant_file_count: 12,
            excluded_vendored_count: 0,
            excluded_generated_count: 0,
            excluded_non_regular_count: 0,
            total_findings: 12,
            high_count: 0,
            medium_count: 12,
            low_count: 0,
            findings: findings.clone(),
            detector_results: vec![InspectionDetectorResult {
                detector_name: "test".to_string(),
                description: "test".to_string(),
                applicability: crate::detectors::DetectorApplicability::Applicable {
                    evidence: "test inputs".to_string(),
                },
                findings,
                execution_time_ms: 0.0,
                error: None,
            }],
            total_scan_time_ms: 0.0,
        };
        let rendered = rendered_findings(&report, 3, false);
        let json = format_json(&report, &rendered, false);
        assert!(json.contains("\"findings\": 12"));
        assert!(json.contains("\"rendered\": 3"));
        assert!(json.contains("\"omitted\": 9"));
        assert!(json.contains("\"operational_blockers\": []"));

        let full = rendered_findings(&report, 3, true);
        assert_eq!(full.len(), 12);
        let json = format_json(&report, &full, true);
        assert!(json.contains("\"rendered\": 12"));
        assert!(json.contains("\"omitted\": 0"));
        assert!(json.contains("\"full_output\": true"));
    }

    use crate::testsupport::{in_child, printed, tmpdir};

    fn quality(flags: &[&str]) -> u8 {
        run(&flags.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn both_spellings_of_every_option_parse() {
        let parsed = |args: &[&str]| {
            parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                .unwrap()
                .unwrap()
        };
        for p in [
            parsed(&[
                "--repo",
                "r",
                "-f",
                "json",
                "-o",
                "o",
                "--detectors",
                "a,,b",
                "--limit",
                "3",
                "--full",
                "--include-generated",
            ]),
            parsed(&[
                "--repo=r",
                "--format=json",
                "--output=o",
                "--detectors=a, b",
                "--limit=3",
                "--full",
                "--include-generated",
            ]),
        ] {
            assert_eq!(
                (p.repo.as_deref(), p.output.as_deref()),
                (Some("r"), Some("o"))
            );
            assert_eq!(
                (p.format.as_str(), p.limit, p.full, p.include_generated),
                ("json", 3, true, true)
            );
            assert_eq!(p.detectors, Some(vec!["a".to_string(), "b".to_string()]));
        }
        for (args, message) in [
            (
                vec!["--detectors=, ,"],
                "--detectors requires at least one name",
            ),
            (vec!["--limit=0"], "--limit must be a positive integer"),
            (vec!["--limit", "x"], "--limit must be a positive integer"),
            (vec!["--format=xml"], "--format must be 'json' or 'md'"),
            (vec!["--nope"], "no such option '--nope'"),
            (vec!["--repo"], "option '--repo' requires an argument"),
        ] {
            let args: Vec<String> = args.into_iter().map(String::from).collect();
            assert_eq!(parse_args(&args).unwrap_err(), message);
        }
    }

    #[test]
    fn markdown_names_skips_locations_and_omissions() {
        let report = |findings: Vec<Finding>| QualityInspection {
            repository_path: "/repo".to_string(),
            tracked_file_count: 2,
            relevant_file_count: 1,
            excluded_vendored_count: 0,
            excluded_generated_count: 0,
            excluded_non_regular_count: 0,
            total_findings: findings.len(),
            high_count: 1,
            medium_count: 1,
            low_count: 1,
            findings,
            detector_results: vec![
                InspectionDetectorResult {
                    detector_name: "ran".to_string(),
                    description: "ran".to_string(),
                    applicability: crate::detectors::DetectorApplicability::Applicable {
                        evidence: "inputs".to_string(),
                    },
                    findings: vec![],
                    execution_time_ms: 0.0,
                    error: None,
                },
                InspectionDetectorResult {
                    detector_name: "test".to_string(),
                    description: "test".to_string(),
                    applicability: crate::detectors::DetectorApplicability::NotApplicable {
                        reason: "no inputs".to_string(),
                    },
                    findings: vec![],
                    execution_time_ms: 0.0,
                    error: None,
                },
            ],
            total_scan_time_ms: 0.0,
        };
        let mut high = finding(0);
        high.severity = Severity::Blocker;
        let mut low = finding(1);
        low.severity = Severity::Info;
        low.line_number = None;
        let full = report(vec![low, finding(2), high]);
        let rendered = rendered_findings(&full, 2, false);
        let markdown = format_markdown(&full, &rendered, false);
        assert!(
            markdown.contains("- `ran`: executed — inputs"),
            "{markdown}"
        );
        assert!(
            markdown.contains("- `test`: skipped — no inputs"),
            "{markdown}"
        );
        assert!(
            markdown.contains("- **high** `src/0.rs:1` — finding 0"),
            "{markdown}"
        );
        assert!(markdown.contains("1 findings omitted."), "{markdown}");
        let all = rendered_findings(&full, 2, true);
        assert!(format_markdown(&full, &all, true).contains("- **low** `src/1.rs` — finding 1"));
        let empty = report(vec![]);
        assert!(
            format_markdown(&empty, &[], false)
                .contains("No suggestions from applicable detectors.")
        );
    }

    #[test]
    fn inspect_writes_reports_and_names_every_failure() {
        let test = concat!(
            module_path!(),
            "::inspect_writes_reports_and_names_every_failure"
        );
        let doomed = tmpdir("quality-cli-cwd");
        let child = in_child(
            test,
            |command| {
                command.current_dir(&doomed);
            },
            "",
            || {
                let tmp = tmpdir("quality-cli");
                let repo = tmp.join("repo");
                std::fs::create_dir_all(&repo).unwrap();
                let status = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(["init", "-q"])
                    .status()
                    .unwrap();
                assert!(status.success());
                let repo = format!("--repo={}", repo.display());
                let report = tmp.join("report.json");
                let output = format!("--output={}", report.display());
                assert_eq!(quality(&[]), 0);
                assert_eq!(quality(&["--help"]), 0);
                assert_eq!(quality(&["code-shape", "--help"]), 0);
                assert_eq!(quality(&["inspect", "--help"]), 0);
                assert_eq!(quality(&["score"]), 2);
                assert_eq!(quality(&["inspect", "--nope"]), 2);
                assert_eq!(quality(&["inspect", "--repo=/nonexistent-aq"]), 2);
                assert_eq!(
                    quality(&["inspect", &format!("--repo={}", tmp.display())]),
                    2
                );
                for names in ["misspelled", "relative-links,misspelled"] {
                    assert_eq!(
                        quality(&["inspect", &repo, "--detectors", names, &output]),
                        2
                    );
                    assert!(!report.exists(), "an incomplete report must not be written");
                }
                assert_eq!(quality(&["inspect", &repo, "--include-generated"]), 0);
                assert_eq!(quality(&["inspect", &repo, "--format=json", &output]), 0);
                assert!(
                    std::fs::read_to_string(&report)
                        .unwrap()
                        .contains("\"repository_quality\"")
                );
                let directory = format!("--output={}", tmp.display());
                assert_eq!(quality(&["inspect", &repo, &directory]), 2);
                // Without --repo the working directory is inspected.
                let doomed = std::env::current_dir().unwrap();
                std::env::set_current_dir(tmp.join("repo")).unwrap();
                assert_eq!(quality(&["inspect"]), 0);
                std::env::set_current_dir(&doomed).unwrap();
                std::fs::remove_dir(&doomed).unwrap();
                assert_eq!(quality(&["inspect"]), 2);
            },
        );
        if let Some(output) = child {
            let (out, err) = printed(&output);
            assert!(out.contains("# Repository Quality Inspection"), "{out}");
            for message in [
                "Error: expected `aethyme quality inspect`",
                "Error: unknown quality detector 'misspelled'",
                "Error: no such option '--nope'",
                "Error: Repository path does not exist",
                "Error: quality inspection requires a Git working tree",
                "Error: could not write quality report to ",
                "Error: could not resolve current directory: ",
            ] {
                assert!(err.contains(message), "{message}: {err}");
            }
        }
    }
}
