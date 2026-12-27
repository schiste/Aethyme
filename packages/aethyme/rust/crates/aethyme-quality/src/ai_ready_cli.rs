//! Native legacy `aethyme ai-ready` compatibility front end.
//!
//! Stdout is byte-compatible with the deleted Click command
//! (`ai_ready` in `src/cli.py` before the flip), verified by the
//! Phase 4 CLI golden capture (python vs router, volatile fields
//! scrubbed). Divergences follow the Phase 2/3 precedent, recorded in
//! the `cli-surface-v1.md` header:
//! - usage errors keep Click's `Error: {message}` line (exact Click
//!   8.3 wording) but drop the preceding usage block;
//! - `--help` prints the Click help body with the router spelling
//!   (`Usage: aethyme ai-ready [OPTIONS]`) instead of
//!   `python -m src.cli ai-ready`;
//! - the interactive progress bar renders as its piped form (the bare
//!   `Scanning repository` label line) on TTYs too — cosmetic only,
//!   scripted output is identical.

use std::path::PathBuf;

use crate::engine::ScorecardEngine;
use crate::format::{format_json, format_markdown};
use crate::model::ScorecardReport;

const HELP: &str = "Usage: aethyme ai-ready [OPTIONS]

  Run the legacy repository-quality scorecard.

  This score does not determine broker or agent readiness. Use
  `aethyme broker status readiness` for operational readiness and `aethyme quality inspect`
  for bounded repository-quality analysis.

Options:
  --repo PATH                  Repository path (defaults to current directory)
  --repo-id TEXT               Repository ID for API mode
  -f, --format [json|md|both]  Output format
  -o, --output PATH            Output file (defaults to stdout)
  --detectors TEXT             Comma-separated list of detectors to run (runs
                               all if not specified)
  --help                       Show this message and exit.
";

#[derive(Debug)]
struct Args {
    repo: Option<String>,
    repo_id: Option<String>,
    format: String,
    output: Option<String>,
    detectors: Option<Vec<String>>,
}

/// Run `ai-ready` with `args` excluding the leading command name.
/// Prints its own output/errors; returns the process exit code.
pub fn run(args: &[String]) -> u8 {
    let parsed = match parse_args(args) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            // --help
            print!("{HELP}");
            return 0;
        }
        Err(message) => {
            eprintln!("Error: {message}");
            return 2;
        }
    };

    eprintln!(
        "Notice: `aethyme ai-ready` is a legacy repository-quality scorecard; its score does not determine operational readiness. Use `aethyme broker status readiness`, or `aethyme quality inspect` for bounded quality suggestions."
    );

    // Determine repository path (Python: Path(repo).resolve() / cwd).
    let repo_path: PathBuf = match &parsed.repo {
        Some(repo) => {
            let given = PathBuf::from(repo);
            // click.Path(exists=True) validated before the command body.
            if !given.exists() {
                eprintln!("Error: Invalid value for '--repo': Path '{repo}' does not exist.");
                return 2;
            }
            std::fs::canonicalize(&given).unwrap_or(given)
        }
        None => match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(e) => {
                eprintln!("Error during scan: {e}");
                return 2;
            }
        },
    };

    println!("Running AI-readiness scorecard on: {}", repo_path.display());
    println!();

    let tenant_id = std::env::var("AETHYME_TENANT_ID")
        .ok()
        .filter(|v| !v.is_empty());

    let engine = match ScorecardEngine::new(&repo_path, parsed.repo_id.clone(), tenant_id) {
        Ok(engine) => engine,
        Err(message) => {
            eprintln!("Error during scan: {message}");
            return 2;
        }
    };

    // click.progressbar prints only its label when output is piped;
    // rendered identically here (see module docs for the TTY note).
    println!("Scanning repository");
    let report = engine.scan(parsed.detectors.as_deref());

    println!();
    println!("Scan completed: Score {}/100", report.score);
    println!(
        "Findings: {} total ({} blockers, {} warnings, {} info)",
        report.total_findings, report.blocker_count, report.warning_count, report.info_count
    );
    println!();

    if let Some(code) = emit_reports(&parsed, &report) {
        return code;
    }

    // Exit code: 0 ready (>=90, no findings above info), 1 warnings,
    // 2 blockers/low score — the exact Python ladder.
    if report.blocker_count > 0 || report.score < 50 {
        2
    } else if report.warning_count > 0 || report.score < 90 {
        1
    } else {
        0
    }
}

fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        repo: None,
        repo_id: None,
        format: "md".to_string(),
        output: None,
        detectors: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        let take_value = |name: &str| -> Result<String, String> {
            match args.get(i + 1) {
                Some(v) => Ok(v.clone()),
                None => Err(format!("Option '{name}' requires an argument.")),
            }
        };
        match arg {
            "--help" => return Ok(None),
            "--repo" => {
                parsed.repo = Some(take_value("--repo")?);
                i += 2;
            }
            "--repo-id" => {
                parsed.repo_id = Some(take_value("--repo-id")?);
                i += 2;
            }
            "--format" | "-f" => {
                parsed.format = take_value(arg)?;
                i += 2;
            }
            "--output" | "-o" => {
                parsed.output = Some(take_value(arg)?);
                i += 2;
            }
            "--detectors" => {
                let raw = take_value("--detectors")?;
                parsed.detectors = Some(raw.split(',').map(|s| s.trim().to_string()).collect());
                i += 2;
            }
            other => {
                if let Some(value) = other.strip_prefix("--repo-id=") {
                    parsed.repo_id = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--repo=") {
                    parsed.repo = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--format=") {
                    parsed.format = value.to_string();
                } else if let Some(value) = other.strip_prefix("--output=") {
                    parsed.output = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--detectors=") {
                    parsed.detectors =
                        Some(value.split(',').map(|s| s.trim().to_string()).collect());
                } else {
                    return Err(format!("No such option '{other}'."));
                }
                i += 1;
            }
        }
    }
    if !["json", "md", "both"].contains(&parsed.format.as_str()) {
        return Err(format!(
            "Invalid value for '--format' / '-f': '{}' is not one of 'json', 'md', 'both'.",
            parsed.format
        ));
    }
    Ok(Some(parsed))
}

/// Report emission: the exact Python branch structure for
/// stdout-vs-file and the `both` basename handling. Returns an exit
/// code on write failure.
fn emit_reports(args: &Args, report: &ScorecardReport) -> Option<u8> {
    let format = args.format.as_str();

    if format == "json" || format == "both" {
        let json_output = format_json(report);
        if let Some(output) = args.output.as_ref().filter(|_| format == "json") {
            let output_path = PathBuf::from(output);
            if let Err(e) = std::fs::write(&output_path, &json_output) {
                eprintln!("Error during scan: {e}");
                return Some(2);
            }
            println!("JSON report written to: {}", output_path.display());
        } else if format == "both" {
            let output_base = args
                .output
                .clone()
                .unwrap_or_else(|| "scorecard-report".to_string());
            let json_path = with_py_suffix(&output_base, ".json");
            let written = match &args.output {
                Some(_) => std::fs::write(&json_path, &json_output),
                None => crate::nofollow::write_default_report(&json_path, &json_output),
            };
            if let Err(e) = written {
                eprintln!("Error during scan: {e}");
                return Some(2);
            }
            println!("JSON report written to: {}", json_path.display());
        } else {
            println!("{json_output}");
        }
    }

    if format == "md" || format == "both" {
        let md_output = format_markdown(report);
        if let Some(output) = args.output.as_ref().filter(|_| format == "md") {
            let output_path = PathBuf::from(output);
            if let Err(e) = std::fs::write(&output_path, &md_output) {
                eprintln!("Error during scan: {e}");
                return Some(2);
            }
            println!("Markdown report written to: {}", output_path.display());
        } else if format == "both" {
            let output_base = args
                .output
                .clone()
                .unwrap_or_else(|| "scorecard-report".to_string());
            let md_path = with_py_suffix(&output_base, ".md");
            let written = match &args.output {
                Some(_) => std::fs::write(&md_path, &md_output),
                None => crate::nofollow::write_default_report(&md_path, &md_output),
            };
            if let Err(e) = written {
                eprintln!("Error during scan: {e}");
                return Some(2);
            }
            println!("Markdown report written to: {}", md_path.display());
        } else {
            println!("{md_output}");
        }
    }

    None
}

/// Python `path if path.suffix == want else path.with_suffix(want)`:
/// keep an exact-suffix path, otherwise REPLACE any existing suffix
/// (`rep.md` becomes `rep.json`, `rep` becomes `rep.json`).
fn with_py_suffix(base: &str, want: &str) -> PathBuf {
    let path = PathBuf::from(base);
    let current = crate::walk::py_suffix(&path);
    if current == want {
        return path;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = if current.is_empty() {
        name
    } else {
        name[..name.len() - current.len()].to_string()
    };
    path.with_file_name(format!("{stem}{want}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_py_suffix_matches_pathlib() {
        assert_eq!(with_py_suffix("rep", ".json"), PathBuf::from("rep.json"));
        assert_eq!(with_py_suffix("rep.md", ".json"), PathBuf::from("rep.json"));
        assert_eq!(
            with_py_suffix("rep.json", ".json"),
            PathBuf::from("rep.json")
        );
        assert_eq!(
            with_py_suffix("a/b.c.md", ".json"),
            PathBuf::from("a/b.c.json")
        );
    }

    #[test]
    fn parse_rejects_click_style_errors() {
        let err = parse_args(&["--format".to_string(), "bogus".to_string()]).unwrap_err();
        assert_eq!(
            err,
            "Invalid value for '--format' / '-f': 'bogus' is not one of 'json', 'md', 'both'."
        );
        let err = parse_args(&["--bogus".to_string()]).unwrap_err();
        assert_eq!(err, "No such option '--bogus'.");
        let err = parse_args(&["--repo".to_string()]).unwrap_err();
        assert_eq!(err, "Option '--repo' requires an argument.");
    }

    use crate::testsupport::{
        build_good_scorecard_repo, build_problematic_scorecard_repo, in_child, printed, tmpdir,
    };

    fn scorecard(flags: &[&str]) -> u8 {
        run(&flags.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn both_spellings_of_every_option_parse() {
        let spaced = parse_args(
            &[
                "--repo",
                ".",
                "--repo-id",
                "r",
                "-o",
                "out",
                "-f",
                "json",
                "--detectors",
                "a, b",
            ]
            .map(String::from),
        )
        .unwrap()
        .unwrap();
        let joined = parse_args(
            &[
                "--repo-id=r",
                "--repo=.",
                "--output=out",
                "--format=json",
                "--detectors=a, b",
            ]
            .map(String::from),
        )
        .unwrap()
        .unwrap();
        for parsed in [&spaced, &joined] {
            assert_eq!(parsed.repo_id.as_deref(), Some("r"));
            assert_eq!(parsed.output.as_deref(), Some("out"));
            assert_eq!(parsed.format, "json");
            assert_eq!(
                parsed.detectors,
                Some(vec!["a".to_string(), "b".to_string()])
            );
        }
        assert_eq!(joined.repo.as_deref(), Some("."));
    }

    #[test]
    fn reports_are_written_and_the_exit_code_follows_the_findings() {
        let test = concat!(
            module_path!(),
            "::reports_are_written_and_the_exit_code_follows_the_findings"
        );
        let child = in_child(
            test,
            |_| {},
            "",
            || {
                let tmp = tmpdir("ai-ready-reports");
                let repo = build_good_scorecard_repo(&tmp).display().to_string();
                let repo = format!("--repo={repo}");
                let out = |name: &str| format!("--output={}", tmp.join(name).display());
                // Without --repo the working directory is scanned.
                std::env::set_current_dir(tmp.join("good-scorecard-repo")).unwrap();
                assert_eq!(scorecard(&[]), 0);
                let problematic = build_problematic_scorecard_repo(&tmp);
                let problematic = format!("--repo={}", problematic.display());
                assert_eq!(scorecard(&[&problematic]), 2);
                assert_eq!(scorecard(&["--help"]), 0);
                assert_eq!(scorecard(&["--nope"]), 2);
                assert_eq!(scorecard(&["--repo=/nonexistent-aq"]), 2);
                assert_eq!(scorecard(&[&repo]), 0);
                assert_eq!(scorecard(&[&repo, "--format=json"]), 0);
                assert_eq!(scorecard(&[&repo, "--format=md", &out("r.md")]), 0);
                assert_eq!(scorecard(&[&repo, "--format=json", &out("r.json")]), 0);
                assert_eq!(scorecard(&[&repo, "--format=both", &out("pair")]), 0);
                for written in ["r.md", "r.json", "pair.md", "pair.json"] {
                    assert!(tmp.join(written).is_file(), "{written}");
                }
                // A directory in the way of each write.
                std::fs::create_dir_all(tmp.join("taken")).unwrap();
                std::fs::create_dir_all(tmp.join("j.json")).unwrap();
                std::fs::create_dir_all(tmp.join("m.md")).unwrap();
                assert_eq!(scorecard(&[&repo, "--format=md", &out("taken")]), 2);
                assert_eq!(scorecard(&[&repo, "--format=json", &out("taken")]), 2);
                assert_eq!(scorecard(&[&repo, "--format=both", &out("j")]), 2);
                assert_eq!(scorecard(&[&repo, "--format=both", &out("m")]), 2);
                // Warnings alone exit 1.
                std::fs::write(
                    tmp.join("good-scorecard-repo/src/api/schema.ts"),
                    "export interface A {\n  payload: any;\n}\n",
                )
                .unwrap();
                assert_eq!(scorecard(&[&repo]), 1);
            },
        );
        if let Some(output) = child {
            let (out, err) = printed(&output);
            assert!(out.contains("Scan completed: Score "), "{out}");
            assert!(out.contains("JSON report written to: "), "{out}");
            assert!(out.contains("Markdown report written to: "), "{out}");
            assert!(out.contains("Usage: aethyme ai-ready"), "{out}");
            assert!(err.contains("Error: No such option '--nope'."), "{err}");
            assert!(
                err.contains("Path '/nonexistent-aq' does not exist."),
                "{err}"
            );
            assert!(err.contains("Error during scan: "), "{err}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn default_report_names_do_not_write_through_links() {
        let test = concat!(
            module_path!(),
            "::default_report_names_do_not_write_through_links"
        );
        let child = in_child(
            test,
            |_| {},
            "",
            || {
                let tmp = tmpdir("ai-ready-links");
                let repo = build_good_scorecard_repo(&tmp).display().to_string();
                let repo = format!("--repo={repo}");
                let outside = tmp.join("outside.txt");
                std::fs::write(&outside, "keep").unwrap();
                let work = tmp.join("work");
                std::fs::create_dir(&work).unwrap();
                std::env::set_current_dir(&work).unwrap();
                for name in ["scorecard-report.json", "scorecard-report.md"] {
                    std::os::unix::fs::symlink(&outside, work.join(name)).unwrap();
                    assert_eq!(scorecard(&[&repo, "--format=both"]), 2, "{name}");
                    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
                    std::fs::remove_file(work.join(name)).unwrap();
                }
                // Without links the default names are written, twice over.
                for _ in 0..2 {
                    assert_eq!(scorecard(&[&repo, "--format=both"]), 0);
                }
                assert!(work.join("scorecard-report.json").is_file());
                assert!(work.join("scorecard-report.md").is_file());
                // A path the caller chose is still followed.
                std::os::unix::fs::symlink(&outside, work.join("mine.md")).unwrap();
                assert_eq!(scorecard(&[&repo, "--format=both", "--output=mine"]), 0);
                assert_ne!(std::fs::read_to_string(&outside).unwrap(), "keep");
            },
        );
        if let Some(output) = child {
            let (_, err) = printed(&output);
            for name in ["scorecard-report.json", "scorecard-report.md"] {
                assert!(err.contains(&format!("{name} is a symbolic link")), "{err}");
            }
        }
    }

    #[test]
    fn a_removed_working_directory_is_reported() {
        let doomed = tmpdir("ai-ready-no-cwd");
        let test = concat!(module_path!(), "::a_removed_working_directory_is_reported");
        let child = in_child(
            test,
            |command| {
                command.current_dir(&doomed);
            },
            "",
            || {
                std::fs::remove_dir(std::env::current_dir().unwrap()).unwrap();
                assert_eq!(scorecard(&[]), 2);
            },
        );
        if let Some(output) = child {
            assert!(printed(&output).1.contains("Error during scan: "));
        }
    }
}
