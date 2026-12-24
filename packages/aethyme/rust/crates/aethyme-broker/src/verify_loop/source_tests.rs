//! Running the source checkout's tests.

use super::*;

pub(super) fn run_source_tests(root: &Path) -> VerifyLoopCommandReport {
    let source_root = GitRepo::discover(root)
        .map(|repo| repo.root().to_path_buf())
        .unwrap_or_else(|_| root.to_path_buf());
    let manifest = source_root.join("packages/aethyme/rust/Cargo.toml");
    let command = vec![
        "cargo".to_string(),
        "test".to_string(),
        "--manifest-path".to_string(),
        manifest.to_string_lossy().into_owned(),
        "-p".to_string(),
        "aethyme-broker".to_string(),
    ];
    if !is_aethyme_source_checkout(&source_root) {
        return VerifyLoopCommandReport {
            attempted: false,
            command,
            status: VerifyLoopStepStatus::Skip,
            exit_code: None,
            duration_ms: 0,
            summary: "not an Aethyme source checkout; broker source tests skipped".into(),
            stdout_tail: Vec::new(),
            stderr_tail: Vec::new(),
        };
    }

    let start = now_ms();
    let output = Command::new("cargo")
        .args(&command[1..])
        .current_dir(&source_root)
        .output();
    let duration_ms = now_ms().saturating_sub(start);
    match output {
        Ok(output) => {
            let stdout_tail = tail_lines(&String::from_utf8_lossy(&output.stdout), 12);
            let stderr_tail = tail_lines(&String::from_utf8_lossy(&output.stderr), 12);
            let status = if output.status.success() {
                VerifyLoopStepStatus::Pass
            } else {
                VerifyLoopStepStatus::Fail
            };
            let summary = first_non_empty(&stdout_tail)
                .or_else(|| first_non_empty(&stderr_tail))
                .unwrap_or_else(|| {
                    if output.status.success() {
                        "cargo test passed".to_string()
                    } else {
                        "cargo test failed".to_string()
                    }
                });
            VerifyLoopCommandReport {
                attempted: true,
                command,
                status,
                exit_code: output.status.code(),
                duration_ms,
                summary,
                stdout_tail,
                stderr_tail,
            }
        }
        Err(err) => VerifyLoopCommandReport {
            attempted: true,
            command,
            status: VerifyLoopStepStatus::Fail,
            exit_code: None,
            duration_ms,
            summary: format!("failed to run cargo test: {err}"),
            stdout_tail: Vec::new(),
            stderr_tail: Vec::new(),
        },
    }
}

fn is_aethyme_source_checkout(root: &Path) -> bool {
    root.join("packages/aethyme/rust/crates/aethyme-broker/Cargo.toml")
        .is_file()
        && root
            .join("packages/aethyme/rust/crates/aethyme-engine/Cargo.toml")
            .is_file()
}

fn first_non_empty(lines: &[String]) -> Option<String> {
    lines.iter().find(|line| !line.trim().is_empty()).cloned()
}

pub(super) fn short_commit(commit: &str) -> &str {
    &commit[..12.min(commit.len())]
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
