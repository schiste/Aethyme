//! CLI for configurable, role-aware source shape diagnostics.

use crate::code_shape::Level;
#[cfg(test)]
use std::path::{Path, PathBuf};

mod analysis;
mod roles;
use analysis::execute;
use roles::{behavior, excluded, supported};

const HELP: &str = "Usage: aethyme quality code-shape [--repo PATH] [--config PATH] [--level warning|error|off] [--format json|md]\n\nAnalyze tracked JavaScript, TypeScript and Python behavior modules.\nDefaults to advisory warnings. Error mode exits 1 for violations and 2 for incomplete analysis.\nConfiguration defaults to .aethyme/code-shape.toml if present.\n";
pub fn run(args: &[String]) -> u8 {
    if args.iter().any(|s| s == "--help" || s == "-h") {
        print!("{HELP}");
        return 0;
    }
    match execute(args) {
        Err(e) => {
            eprintln!("Error: {e}");
            2
        }
        Ok((report, json)) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).expect("report serializes")
                );
            } else {
                println!(
                    "Code shape: {} behavior files; {} findings; analysis {}",
                    report.behavior_files,
                    report.findings.len(),
                    if report.complete {
                        "complete"
                    } else {
                        "incomplete"
                    }
                );
                for finding in &report.findings {
                    println!(
                        "{:?}: {}: {} is {}; expected {}",
                        finding.violation.level,
                        finding.file,
                        finding.violation.metric,
                        finding.violation.actual,
                        finding.violation.expected
                    );
                }
                for problem in &report.incomplete {
                    println!("incomplete: {problem}");
                }
            }
            if report.level == Level::Error && !report.complete {
                2
            } else if report.level == Level::Error && !report.findings.is_empty() {
                1
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_and_tests_are_excluded() {
        assert!(!behavior(Path::new("src/index.ts"), &[]));
        assert!(!behavior(Path::new("src/adapters/api.ts"), &[]));
        assert!(behavior(Path::new("src/order.ts"), &[]));
        assert!(excluded(Path::new("src/order.test.ts")));
    }
    #[test]
    fn warning_error_config_and_incomplete_imports_work_end_to_end() {
        use std::{
            fs,
            process::Command,
            time::{SystemTime, UNIX_EPOCH},
        };
        let root = std::env::temp_dir().join(format!(
            "aethyme-shape-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["init", "-q"])
                .status()
                .unwrap()
                .success()
        );
        fs::write(
            root.join("src/behavior.ts"),
            "export function go() { return 1; }\n",
        )
        .unwrap();
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["add", "."])
                .status()
                .unwrap()
                .success()
        );
        let args = vec!["--repo".into(), root.display().to_string()];
        let (report, _) = execute(&args).unwrap();
        assert!(report.complete);
        assert!(!report.findings.is_empty());
        assert_eq!(run(&args), 0);
        let mut enforce = args.clone();
        enforce.extend(["--level".into(), "error".into()]);
        assert_eq!(run(&enforce), 1);
        fs::write(
            root.join("src/behavior.ts"),
            "import x from 'unknown'; export function go() { return x; }\n",
        )
        .unwrap();
        let (report, _) = execute(&enforce).unwrap();
        assert!(!report.complete);
        assert_eq!(run(&enforce), 2);
        let config = root.join("shape.toml");
        fs::write(
            &config,
            "external_imports = ['unknown']\n[policy]\nmin_source_lines = 1\nmin_callables = 1\n",
        )
        .unwrap();
        enforce.extend(["--config".into(), config.display().to_string()]);
        assert_eq!(run(&enforce), 0);
        fs::remove_dir_all(root).unwrap();
    }

    use crate::testsupport::{in_child, printed, tmpdir};

    fn shape(flags: &[&str]) -> u8 {
        run(&flags.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn repository(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = tmpdir(tag);
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        for args in [["init", "-q"], ["add", "-A"]] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        }
        root
    }

    #[test]
    fn composition_roots_and_roles_are_not_behavior_files() {
        for path in [
            "apps/web/src/main.ts",
            "apps/web/src/App.tsx",
            "backend/manage.py",
            "Agents/run.py",
            "devops/a.py",
            "scripts/a.ts",
            "views_user.py",
            "a.d.ts",
            "types/a.ts",
        ] {
            assert!(!behavior(Path::new(path), &[]), "{path}");
        }
        assert!(!behavior(
            Path::new("legacy/a.ts"),
            &["legacy/".to_string()]
        ));
        assert!(!behavior(Path::new("a.ts"), &["a.ts".to_string()]));
        assert!(behavior(Path::new("apps/web/src/order.ts"), &[]));
        assert!(excluded(Path::new("a/test_x.py")) && excluded(Path::new("a/x.stories.tsx")));
    }

    #[test]
    fn options_configuration_and_output_are_validated() {
        let test = concat!(
            module_path!(),
            "::options_configuration_and_output_are_validated"
        );
        let child = in_child(
            test,
            |_| {},
            "",
            || {
                let root = repository(
                    "shape-options",
                    &[(
                        "src/a.ts",
                        "import x from 'unknown'; export function go() { return x; }\n",
                    )],
                );
                let repo = root.display().to_string();
                let repo = repo.as_str();
                let config = root.join("shape.toml");
                let config_arg = config.display().to_string();
                let with_config = |content: &str| {
                    std::fs::write(&config, content).unwrap();
                    shape(&["--repo", repo, "--config", &config_arg])
                };
                assert_eq!(shape(&["--help"]), 0);
                assert_eq!(shape(&["--repo", repo, "-f", "md"]), 0);
                assert_eq!(shape(&["--repo", repo, "--format", "json"]), 0);
                assert_eq!(shape(&["--repo", repo, "--level", "warning"]), 0);
                assert_eq!(
                    shape(&["--repo", repo, "--level", "off", "--format", "json"]),
                    0
                );
                assert_eq!(shape(&["--repo", repo, "--format", "xml"]), 2);
                assert_eq!(shape(&["--repo", repo, "--level", "loud"]), 2);
                assert_eq!(shape(&["--repo", repo, "--level"]), 2);
                assert_eq!(shape(&["--bogus"]), 2);
                assert_eq!(
                    shape(&["--repo", repo, "--config", "/nonexistent-aq.toml"]),
                    2
                );
                assert_eq!(with_config("not toml ="), 2);
                for alias in ["'@' = 'src'", "'./' = 'src'", "'@/' = '../out'"] {
                    assert_eq!(with_config(&format!("[aliases]\n{alias}\n")), 2, "{alias}");
                }
                assert_eq!(with_config("[aliases]\n'@/' = './src'\n"), 0);
                assert_eq!(with_config("exclude = ['src']\n"), 0);
                std::fs::create_dir_all(root.join(".aethyme/code-shape.toml")).unwrap();
                assert_eq!(shape(&["--repo", repo]), 2);
                let empty = repository("shape-empty", &[("README.md", "x\n")]);
                assert_eq!(shape(&["--repo", &empty.display().to_string()]), 2);
            },
        );
        if let Some(output) = child {
            let (out, err) = printed(&output);
            assert!(out.contains("Code shape: 1 behavior files;"), "{out}");
            assert!(out.contains("analysis incomplete"), "{out}");
            assert!(
                out.contains("incomplete: src/a.ts: unresolved package or alias unknown"),
                "{out}"
            );
            assert!(out.contains("Code shape: 0 behavior files;"), "{out}");
            assert!(out.contains("\"level\": \"off\""), "{out}");
            for message in [
                "--format must be json or md",
                "--level must be warning, error or off",
                "--level requires a value",
                "unknown option --bogus",
                "cannot read /nonexistent-aq.toml",
                "invalid ",
                "invalid alias \"@\"",
                "cannot read ",
                "no eligible JavaScript, TypeScript or Python files found",
            ] {
                assert!(err.contains(message), "{message}: {err}");
            }
        }
    }

    #[test]
    fn incomplete_analysis_drops_dependency_findings_only() {
        let root = repository(
            "shape-incomplete",
            &[
                (
                    "src/a.ts",
                    "import './b'; import x from 'unknown'; export function go() {}\n",
                ),
                ("src/b.ts", "import './a'; export function back() {}\n"),
            ],
        );
        let args = ["--repo".to_string(), root.display().to_string()];
        let (report, _) = execute(&args).unwrap();
        assert!(!report.complete && !report.findings.is_empty());
        assert!(
            report
                .findings
                .iter()
                .all(|f| !f.violation.metric.starts_with("runtime_"))
        );
    }
}
