use std::cmp::Ordering;
use std::path::PathBuf;

use serde::Serialize;

use crate::engine::ScorecardEngine;
use crate::model::{Finding, QualityInspection, Severity};
use crate::snapshot::GeneratedFiles;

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

#[derive(Debug)]
struct Args {
    repo: Option<String>,
    format: String,
    output: Option<String>,
    detectors: Option<Vec<String>>,
    limit: usize,
    full: bool,
    include_generated: bool,
}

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

fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        repo: None,
        format: "md".to_string(),
        output: None,
        detectors: None,
        limit: DEFAULT_FINDING_LIMIT,
        full: false,
        include_generated: false,
    };
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        let value = |name: &str| {
            args.get(index + 1)
                .cloned()
                .ok_or_else(|| format!("option '{name}' requires an argument"))
        };
        match argument {
            "--help" => return Ok(None),
            "--repo" => {
                parsed.repo = Some(value("--repo")?);
                index += 2;
            }
            "--format" | "-f" => {
                parsed.format = value(argument)?;
                index += 2;
            }
            "--output" | "-o" => {
                parsed.output = Some(value(argument)?);
                index += 2;
            }
            "--detectors" => {
                parsed.detectors = Some(split_detectors(&value("--detectors")?));
                index += 2;
            }
            "--limit" => {
                parsed.limit = parse_limit(&value("--limit")?)?;
                index += 2;
            }
            "--full" => {
                parsed.full = true;
                index += 1;
            }
            "--include-generated" => {
                parsed.include_generated = true;
                index += 1;
            }
            other => {
                if let Some(value) = other.strip_prefix("--repo=") {
                    parsed.repo = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--format=") {
                    parsed.format = value.to_string();
                } else if let Some(value) = other.strip_prefix("--output=") {
                    parsed.output = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--detectors=") {
                    parsed.detectors = Some(split_detectors(value));
                } else if let Some(value) = other.strip_prefix("--limit=") {
                    parsed.limit = parse_limit(value)?;
                } else {
                    return Err(format!("no such option '{other}'"));
                }
                index += 1;
            }
        }
    }
    if !["json", "md"].contains(&parsed.format.as_str()) {
        return Err("--format must be 'json' or 'md'".to_string());
    }
    Ok(Some(parsed))
}

fn split_detectors(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_limit(value: &str) -> Result<usize, String> {
    let limit = value
        .parse::<usize>()
        .map_err(|_| "--limit must be a positive integer".to_string())?;
    if limit == 0 {
        return Err("--limit must be a positive integer".to_string());
    }
    Ok(limit)
}

fn rendered_findings(report: &QualityInspection, limit: usize, full: bool) -> Vec<Finding> {
    let mut findings = report.findings.clone();
    findings.sort_by(compare_findings);
    if !full {
        findings.truncate(limit);
    }
    findings
}

fn compare_findings(left: &Finding, right: &Finding) -> Ordering {
    severity_rank(left.severity)
        .cmp(&severity_rank(right.severity))
        .then_with(|| left.detector.cmp(&right.detector))
        .then_with(|| left.file_path.cmp(&right.file_path))
        .then_with(|| left.line_number.cmp(&right.line_number))
        .then_with(|| left.message.cmp(&right.message))
}

fn severity_rank(severity: Severity) -> u8 {
    match severity {
        Severity::Blocker => 0,
        Severity::Warning => 1,
        Severity::Info => 2,
    }
}

fn quality_level(severity: Severity) -> &'static str {
    match severity {
        Severity::Blocker => "high",
        Severity::Warning => "medium",
        Severity::Info => "low",
    }
}

#[derive(Serialize)]
struct JsonInspection<'a> {
    schema_version: u32,
    kind: &'static str,
    advisory_only: bool,
    operational_readiness: JsonReadiness,
    repository: JsonRepository<'a>,
    totals: JsonTotals,
    detectors: Vec<JsonDetector<'a>>,
    findings: Vec<JsonFinding<'a>>,
}

#[derive(Serialize)]
struct JsonReadiness {
    authoritative: bool,
    affects_readiness: bool,
    operational_blockers: &'static [&'static str],
    command: &'static str,
}

#[derive(Serialize)]
struct JsonRepository<'a> {
    path: &'a str,
    source: &'static str,
    tracked_files: usize,
    relevant_files: usize,
    excluded_vendored: usize,
    excluded_generated: usize,
    excluded_non_regular: usize,
}

#[derive(Serialize)]
struct JsonTotals {
    findings: usize,
    high: usize,
    medium: usize,
    low: usize,
    rendered: usize,
    omitted: usize,
    full_output: bool,
}

#[derive(Serialize)]
struct JsonDetector<'a> {
    name: &'a str,
    description: &'a str,
    status: &'static str,
    applicability_reason: &'a str,
    findings: usize,
    error: Option<&'a str>,
}

#[derive(Serialize)]
struct JsonFinding<'a> {
    detector: &'a str,
    quality_level: &'static str,
    operational_blocker: bool,
    message: &'a str,
    file: &'a str,
    line: Option<i64>,
    evidence: Option<&'a str>,
    suggestion: Option<&'a str>,
}

fn format_json(report: &QualityInspection, rendered: &[Finding], full: bool) -> String {
    let json = JsonInspection {
        schema_version: 1,
        kind: "repository_quality",
        advisory_only: true,
        operational_readiness: JsonReadiness {
            authoritative: false,
            affects_readiness: false,
            operational_blockers: &[],
            command: "aethyme broker status readiness",
        },
        repository: JsonRepository {
            path: &report.repository_path,
            source: "tracked_relevant_files",
            tracked_files: report.tracked_file_count,
            relevant_files: report.relevant_file_count,
            excluded_vendored: report.excluded_vendored_count,
            excluded_generated: report.excluded_generated_count,
            excluded_non_regular: report.excluded_non_regular_count,
        },
        totals: JsonTotals {
            findings: report.total_findings,
            high: report.high_count,
            medium: report.medium_count,
            low: report.low_count,
            rendered: rendered.len(),
            omitted: report.total_findings.saturating_sub(rendered.len()),
            full_output: full,
        },
        detectors: report
            .detector_results
            .iter()
            .map(|result| JsonDetector {
                name: &result.detector_name,
                description: &result.description,
                status: if result.applicability.is_applicable() {
                    "executed"
                } else {
                    "skipped"
                },
                applicability_reason: result.applicability.reason(),
                findings: result.findings.len(),
                error: result.error.as_deref(),
            })
            .collect(),
        findings: rendered
            .iter()
            .map(|finding| JsonFinding {
                detector: &finding.detector,
                quality_level: quality_level(finding.severity),
                operational_blocker: false,
                message: &finding.message,
                file: &finding.file_path,
                line: finding.line_number,
                evidence: finding.evidence.as_deref(),
                suggestion: finding.suggestion.as_deref(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&json).expect("quality inspection serializes")
}

fn format_markdown(report: &QualityInspection, rendered: &[Finding], full: bool) -> String {
    let mut lines = vec![
        "# Repository Quality Inspection".to_string(),
        String::new(),
        "> Advisory repository-quality suggestions only. Run `aethyme broker status readiness` for operational readiness.".to_string(),
        String::new(),
        format!("Repository: `{}`", report.repository_path),
        format!("Tracked/relevant files: {}/{}", report.tracked_file_count, report.relevant_file_count),
        format!("Findings: {} total ({} high, {} medium, {} low)", report.total_findings, report.high_count, report.medium_count, report.low_count),
        format!("Rendered: {}; omitted: {}", rendered.len(), report.total_findings.saturating_sub(rendered.len())),
        String::new(),
        "## Detector applicability".to_string(),
        String::new(),
    ];
    for detector in &report.detector_results {
        let status = if detector.applicability.is_applicable() {
            "executed"
        } else {
            "skipped"
        };
        lines.push(format!(
            "- `{}`: {} — {}",
            detector.detector_name,
            status,
            detector.applicability.reason()
        ));
    }
    lines.extend([
        String::new(),
        "## Quality suggestions".to_string(),
        String::new(),
    ]);
    for finding in rendered {
        let location = finding.line_number.map_or_else(
            || finding.file_path.clone(),
            |line| format!("{}:{line}", finding.file_path),
        );
        lines.push(format!(
            "- **{}** `{}` — {}",
            quality_level(finding.severity),
            location,
            finding.message
        ));
    }
    if rendered.is_empty() {
        lines.push("No suggestions from applicable detectors.".to_string());
    }
    let omitted = report.total_findings.saturating_sub(rendered.len());
    if omitted > 0 && !full {
        lines.extend([
            String::new(),
            format!("{omitted} findings omitted. Rerun with `--full` to render all findings."),
        ]);
    }
    lines.join("\n")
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
