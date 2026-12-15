//! `proof check`: the gate must never fail because it could not look.
//! Every input error (no Git checkout, an unreadable `[proof]` table, no
//! working directory) becomes a passing report that says `unavailable:`;
//! only a replayed refutation of unchanged bytes exits non-zero.

use std::path::Path;

use super::proof::print;
use super::proof_render::render_check;
use super::*;
use crate::proof_lane::{self, ProofCheckReport, ProofConfig};

fn check_report(cwd: &Path, head: &str) -> ProofCheckReport {
    let main_root = match crate::GitRepo::discover(cwd).and_then(|repo| repo.main_root()) {
        Ok(root) => root,
        Err(error) => {
            return ProofCheckReport::unavailable(
                false,
                &format!("not inside a Git checkout: {error}"),
            );
        }
    };
    match ProofConfig::load(&main_root) {
        Ok(config) => proof_lane::check(&config, &main_root, cwd, head),
        Err(error) => ProofCheckReport::unavailable(
            false,
            &format!("cannot read the [proof] config: {error}"),
        ),
    }
}

pub(super) fn run_check(parsed: &Parsed) -> Result<(), UsageError> {
    let report = match std::env::current_dir() {
        Ok(cwd) => check_report(&cwd, parsed.head.as_deref().unwrap_or("HEAD")),
        Err(error) => ProofCheckReport::unavailable(
            false,
            &format!("cannot resolve the working directory: {error}"),
        ),
    };
    print(parsed.json, &report, || render_check(&report))?;
    if report.passed {
        Ok(())
    } else {
        Err(UsageError::SilentExit(crate::exit_status::FAILED))
    }
}

#[cfg(test)]
mod tests {
    use super::check_report;

    fn git_init(dir: &std::path::Path) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(["init", "-q", "-b", "main"])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn a_directory_outside_a_git_checkout_passes_as_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let report = check_report(&dir.path().canonicalize().unwrap(), "HEAD");
        assert!(report.passed);
        assert!(
            report.explanation.starts_with("unavailable:"),
            "{}",
            report.explanation
        );
    }

    #[test]
    fn a_bad_proof_config_or_unparseable_toml_passes_as_unavailable() {
        for config in ["[proof]\nbudget = 7\n", "[proof\nnot toml"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            git_init(&root);
            std::fs::create_dir_all(root.join(".aethyme")).unwrap();
            std::fs::write(root.join(".aethyme/config.toml"), config).unwrap();
            let report = check_report(&root, "HEAD");
            assert!(report.passed, "{config}");
            assert!(
                report.explanation.starts_with("unavailable:"),
                "{}",
                report.explanation
            );
        }
    }
}
