//! Local binary/source drift detection.
//!
//! The broker can run against any repository, but source-drift comparison
//! is only meaningful when the target repository is the Aethyme source
//! checkout itself. In that case, compare the running binary's build
//! revision/commit to the repository's `aethyme/integration` branch.

use crate::git::{GitError, GitRepo};
use crate::merge::PromoteConfig;
use std::path::Path;

mod commits;
mod drift_status;
mod inspection;
mod labels;
mod start_warning;

use commits::is_aethyme_source_checkout;
use commits::non_empty;
use commits::resolve_binary_commit;
pub(crate) use inspection::inspect_version_with_binary;
use labels::binary_label;
use labels::commitish_from_label;
use labels::short_commit;
pub(crate) use start_warning::broker_start_warning;
#[cfg(test)]
use start_warning::broker_start_warning_with_binary;

/// Changes that can make an installed broker unsafe to use with the source
/// checkout it is coordinating. Keep this list deliberately narrow: a docs,
/// engine, or unrelated CLI change should not turn every session start into a
/// stale-binary warning. Entries are path prefixes: one without `.rs` also
/// covers the modules split out into the directory of that name.
const BROKER_CORRECTNESS_PATHS: &[&str] = &[
    "packages/aethyme/rust/crates/aethyme-broker/src/reclaim/",
    "packages/aethyme/rust/crates/aethyme-broker/src/operations",
    "packages/aethyme/rust/crates/aethyme-broker/src/gates",
    "packages/aethyme/rust/crates/aethyme-broker/src/retention.rs",
    "packages/aethyme/rust/crates/aethyme-broker/src/gc.rs",
    "packages/aethyme/rust/crates/aethyme-broker/src/gc/",
    "packages/aethyme/rust/crates/aethyme-broker/src/reclaim.rs",
];

#[derive(Debug, Clone, serde::Serialize)]
pub struct BinaryBuild {
    pub version: String,
    /// Stable source identity: exact commit OID plus `-dirty` when tracked files differ.
    pub revision: Option<String>,
    /// Compatibility alias retained for older event readers.
    pub describe: Option<String>,
    pub commit: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct VersionDriftReport {
    pub binary: BinaryBuild,
    pub repo_is_aethyme_source: bool,
    pub integration_branch: String,
    pub integration_head: Option<String>,
    pub integration_describe: Option<String>,
    pub release_tag: Option<String>,
    pub status: VersionDriftStatus,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionDriftStatus {
    Current,
    BehindIntegration,
    ReleaseBehindIntegration,
    AheadOfIntegration,
    NotAethymeSource,
    Unknown,
}

pub fn current_binary_build() -> BinaryBuild {
    let identity = aethyme_engine::build_identity::current();
    let revision = non_empty(Some(identity.revision.as_str()));
    BinaryBuild {
        version: env!("CARGO_PKG_VERSION").to_string(),
        describe: revision.clone(),
        revision,
        commit: non_empty(Some(identity.commit.as_str())),
        path: std::env::current_exe()
            .ok()
            .map(|path| path.to_string_lossy().into_owned()),
    }
}

pub fn inspect_version(main_root: &Path) -> VersionDriftReport {
    inspect_version_with_binary(main_root, current_binary_build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    fn sh(cwd: &Path, args: &[&str]) {
        let mut git = Command::new("git");
        for (key, _) in
            std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
        {
            git.env_remove(key);
        }
        let status = git
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
            .status;
        assert!(status.success(), "git {args:?} failed");
    }

    fn marker_source_checkout(root: &Path) {
        let broker = root.join("packages/aethyme/rust/crates/aethyme-broker");
        let engine = root.join("packages/aethyme/rust/crates/aethyme-engine");
        std::fs::create_dir_all(&broker).unwrap();
        std::fs::create_dir_all(&engine).unwrap();
        std::fs::write(
            broker.join("Cargo.toml"),
            "[package]\nname = \"aethyme-broker\"\n",
        )
        .unwrap();
        std::fs::write(
            engine.join("Cargo.toml"),
            "[package]\nname = \"aethyme-engine\"\n",
        )
        .unwrap();
    }

    fn binary(commit: &str, describe: &str) -> BinaryBuild {
        BinaryBuild {
            version: "0.1.1".into(),
            revision: Some(commit.into()),
            describe: Some(describe.into()),
            commit: Some(commit.into()),
            path: Some("/tmp/aethyme".into()),
        }
    }

    #[test]
    fn release_binary_behind_integration_is_detected() {
        let tmp = tempfile::tempdir().unwrap();
        sh(tmp.path(), &["init", "-q", "-b", "main"]);
        marker_source_checkout(tmp.path());
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "release"]);
        sh(tmp.path(), &["tag", "v0.1.1"]);
        let release = GitRepo::discover(tmp.path())
            .unwrap()
            .head_commit()
            .unwrap();

        std::fs::write(tmp.path().join("README.md"), "new broker work\n").unwrap();
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "new"]);
        sh(
            tmp.path(),
            &["update-ref", "refs/heads/aethyme/integration", "HEAD"],
        );

        let report = inspect_version_with_binary(tmp.path(), binary(&release, "v0.1.1"));
        assert_eq!(report.status, VersionDriftStatus::ReleaseBehindIntegration);
        assert!(report.message.contains("newer unreleased broker changes"));
    }

    #[test]
    fn legacy_tag_label_does_not_override_resolved_binary_commit() {
        let tmp = tempfile::tempdir().unwrap();
        sh(tmp.path(), &["init", "-q", "-b", "main"]);
        marker_source_checkout(tmp.path());
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "release"]);
        sh(tmp.path(), &["tag", "v0.1.1"]);

        std::fs::write(tmp.path().join("README.md"), "intermediate commit\n").unwrap();
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "intermediate"]);
        let intermediate = GitRepo::discover(tmp.path())
            .unwrap()
            .head_commit()
            .unwrap();

        let operations = tmp
            .path()
            .join("packages/aethyme/rust/crates/aethyme-broker/src/operations.rs");
        std::fs::create_dir_all(operations.parent().unwrap()).unwrap();
        std::fs::write(operations, "new broker correctness code\n").unwrap();
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "integration change"]);
        sh(
            tmp.path(),
            &["update-ref", "refs/heads/aethyme/integration", "HEAD"],
        );

        let report = inspect_version_with_binary(tmp.path(), binary(&intermediate, "v0.1.1"));
        assert_eq!(report.status, VersionDriftStatus::BehindIntegration);
    }

    #[test]
    fn matching_binary_and_integration_is_current() {
        let tmp = tempfile::tempdir().unwrap();
        sh(tmp.path(), &["init", "-q", "-b", "main"]);
        marker_source_checkout(tmp.path());
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "current"]);
        sh(
            tmp.path(),
            &["update-ref", "refs/heads/aethyme/integration", "HEAD"],
        );
        let head = GitRepo::discover(tmp.path())
            .unwrap()
            .head_commit()
            .unwrap();

        let report = inspect_version_with_binary(tmp.path(), binary(&head, "v0.1.1-1-g1234567"));
        assert_eq!(report.status, VersionDriftStatus::Current);
    }

    #[test]
    fn expired_git_deadline_does_not_masquerade_as_missing_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        sh(&root, &["init", "-q", "-b", "main"]);
        marker_source_checkout(&root);
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-qm", "source checkout"]);
        assert!(GitRepo::discover(&root).is_ok());

        let report = crate::git::with_git_deadline(Duration::ZERO, || {
            inspect_version_with_binary(&root, binary("deadbeef", "v0.1.1"))
        });

        assert_eq!(report.status, VersionDriftStatus::Unknown);
        assert!(report.repo_is_aethyme_source);
        assert!(report.integration_head.is_none());
        assert!(report.message.contains("timed out"), "{}", report.message);
        assert!(
            !report.message.contains("not inside a git repository"),
            "{}",
            report.message
        );
    }

    #[test]
    fn actual_non_repository_keeps_its_specific_diagnostic() {
        let tmp = tempfile::tempdir().unwrap();

        let report = inspect_version_with_binary(tmp.path(), binary("deadbeef", "v0.1.1"));

        assert_eq!(report.status, VersionDriftStatus::Unknown);
        assert_eq!(
            report.message,
            "not inside a git repository; cannot compare CLI build to repo state"
        );
    }

    #[test]
    fn ordinary_target_repo_is_not_compared_to_binary_source() {
        let tmp = tempfile::tempdir().unwrap();
        sh(tmp.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "target repo\n").unwrap();
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "init"]);
        sh(
            tmp.path(),
            &["update-ref", "refs/heads/aethyme/integration", "HEAD"],
        );

        let report = inspect_version_with_binary(tmp.path(), binary("deadbeef", "v0.1.1"));
        assert_eq!(report.status, VersionDriftStatus::NotAethymeSource);
    }

    #[test]
    fn session_start_warns_for_stale_broker_correctness_code() {
        let tmp = tempfile::tempdir().unwrap();
        sh(tmp.path(), &["init", "-q", "-b", "main"]);
        marker_source_checkout(tmp.path());
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "installed build"]);
        let installed = GitRepo::discover(tmp.path())
            .unwrap()
            .head_commit()
            .unwrap();

        let operations = tmp
            .path()
            .join("packages/aethyme/rust/crates/aethyme-broker/src/operations.rs");
        std::fs::create_dir_all(operations.parent().unwrap()).unwrap();
        std::fs::write(operations, "new broker correctness code\n").unwrap();
        sh(tmp.path(), &["add", "-A"]);
        sh(tmp.path(), &["commit", "-qm", "broker correctness fix"]);

        let warning = broker_start_warning_with_binary(tmp.path(), binary(&installed, "v0.1.1"))
            .expect("a correctness change after the installed build must warn");
        assert!(warning.contains("predates main"), "{warning}");
        assert!(warning.contains("operations.rs"), "{warning}");
        assert!(warning.contains("advisory"), "{warning}");
    }

    #[test]
    fn session_start_ignores_unrelated_drift_and_missing_main() {
        let docs_only = tempfile::tempdir().unwrap();
        sh(docs_only.path(), &["init", "-q", "-b", "main"]);
        marker_source_checkout(docs_only.path());
        sh(docs_only.path(), &["add", "-A"]);
        sh(docs_only.path(), &["commit", "-qm", "installed build"]);
        let installed = GitRepo::discover(docs_only.path())
            .unwrap()
            .head_commit()
            .unwrap();
        std::fs::write(docs_only.path().join("README.md"), "docs\n").unwrap();
        sh(docs_only.path(), &["add", "-A"]);
        sh(docs_only.path(), &["commit", "-qm", "docs change"]);
        assert!(
            broker_start_warning_with_binary(docs_only.path(), binary(&installed, "v0.1.1"),)
                .is_none()
        );

        let no_main = tempfile::tempdir().unwrap();
        sh(no_main.path(), &["init", "-q", "-b", "feature"]);
        marker_source_checkout(no_main.path());
        sh(no_main.path(), &["add", "-A"]);
        sh(no_main.path(), &["commit", "-qm", "feature"]);
        let installed = GitRepo::discover(no_main.path())
            .unwrap()
            .head_commit()
            .unwrap();
        let gates = no_main
            .path()
            .join("packages/aethyme/rust/crates/aethyme-broker/src/gates.rs");
        std::fs::create_dir_all(gates.parent().unwrap()).unwrap();
        std::fs::write(gates, "new gate code\n").unwrap();
        sh(no_main.path(), &["add", "-A"]);
        sh(no_main.path(), &["commit", "-qm", "gate change"]);
        assert!(
            broker_start_warning_with_binary(no_main.path(), binary(&installed, "v0.1.1"),)
                .is_none()
        );
    }
}
