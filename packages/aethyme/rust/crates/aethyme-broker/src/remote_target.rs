//! Canonical, credential-free identity for a configured Git remote.
//!
//! A remote's transport spelling is not its coordination identity:
//! `https://host/owner/repo.git`, `ssh://git@host/owner/repo.git`, and
//! `git@host:owner/repo.git` must serialize writes through the same lock.
//! Resolution therefore separates normalized identity from the sanitized
//! fetch/push URLs retained as operator evidence.

use crate::git::{GitError, GitRepo};
use std::path::{Component, Path, PathBuf};

mod command_arguments;
mod defaults;
mod flag_options;
mod inspection;
mod local_url;
mod normalization;
mod resolution;
mod url_parsing;
mod url_shape;

use command_arguments::command_name;
use command_arguments::command_remote_argument;
use defaults::default_command_remote;
use defaults::normalize_assertion;
use defaults::validate_remote_name;
use flag_options::option_is_flag;
pub(crate) use inspection::inspection_push_url;
use local_url::parse_file_url;
use local_url::parse_local_path;
use normalization::canonical_repository_path;
use normalization::normalize_host;
use normalization::normalize_repository_path;
use normalization::strip_dot_git;
pub use resolution::resolve_remote_command_target;
pub use resolution::resolve_remote_target;
use url_parsing::parse_remote_url;
use url_shape::looks_like_scp;
use url_shape::strip_query_and_fragment;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteUrlSyntax {
    Http,
    Https,
    Ssh,
    Git,
    Scp,
    File,
    LocalPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteUrlSource {
    GitRemoteGetUrl,
    GitRemoteGetPushUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RemoteUrlEvidence {
    pub source: RemoteUrlSource,
    pub syntax: RemoteUrlSyntax,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAssertionEvidence {
    NotSupplied,
    MatchedRepositoryPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteIdentityEvidence {
    FetchAndPushMatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteCommandSelectionEvidence {
    ExplicitArgument,
    GitPushRepositoryOption,
    BranchPushRemote,
    RemotePushDefault,
    BranchRemote,
    OriginFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RemoteResolutionEvidence {
    pub command_selection: RemoteCommandSelectionEvidence,
    pub fetch: RemoteUrlEvidence,
    pub push: RemoteUrlEvidence,
    pub identity: RemoteIdentityEvidence,
    pub caller_assertion: RemoteAssertionEvidence,
}

/// Fully resolved identity of one configured Git remote.
///
/// Raw Git configuration values never enter this type. Both URL fields are
/// credential-free normalized renderings safe for plans, journals, and JSON.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ResolvedRemoteTarget {
    pub normalized_host: String,
    pub repository_path: String,
    pub coordination_key: String,
    pub display_slug: String,
    pub remote_name: String,
    pub fetch_url: String,
    pub push_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller_assertion: Option<String>,
    pub evidence: RemoteResolutionEvidence,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteTargetError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("push endpoint does not match the operation's recorded repository identity")]
    RecordedIdentityMismatch,
    #[error("remote name must be non-empty and contain no control characters")]
    InvalidRemoteName,
    #[error("{role} remote URL uses an unsupported or invalid Git URL form: {reason}")]
    InvalidUrl {
        role: &'static str,
        reason: &'static str,
    },
    #[error(
        "remote fetch and push URLs identify different repositories ({fetch_key} vs {push_key})"
    )]
    FetchPushMismatch { fetch_key: String, push_key: String },
    #[error("caller repository assertion is invalid: {reason}")]
    InvalidAssertion { reason: &'static str },
    #[error(
        "caller repository assertion {assertion:?} does not match resolved repository {resolved:?}"
    )]
    AssertionMismatch { assertion: String, resolved: String },
    #[error(
        "configured remote {remote:?} has {count} push URLs; remote Git coordination requires exactly one"
    )]
    AmbiguousPushUrls { remote: String, count: usize },
    #[error(
        "Git command {command:?} does not have a supported single-remote coordination contract"
    )]
    UnsupportedRemoteCommand { command: String },
    #[error("unsupported {command} option {option:?} prevents deterministic remote resolution")]
    UnsupportedCommandOption {
        command: &'static str,
        option: String,
    },
    #[error("{command} targets multiple remotes; coordinated Git requires exactly one")]
    MultipleCommandRemotes { command: &'static str },
    #[error(
        "cannot determine the target remote for git {command}; name a configured remote explicitly"
    )]
    MissingCommandRemote { command: &'static str },
    #[error("git {command} target does not name a configured remote")]
    UnknownCommandRemote { command: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedRemoteUrl {
    normalized_host: String,
    repository_path: String,
    coordination_key: String,
    sanitized_url: String,
    syntax: RemoteUrlSyntax,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn configured_repo() -> (tempfile::TempDir, GitRepo) {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let output = Command::new("git")
            .args([
                "remote",
                "add",
                "origin",
                "https://github.com/Owner/Repo.git",
            ])
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let repo = GitRepo::discover(root.path()).unwrap();
        (root, repo)
    }

    fn git(repo: &GitRepo, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(repo.root())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn network_syntaxes_share_one_coordination_identity() {
        let root = Path::new("/repo");
        let cases = [
            (
                "https://token:secret@GitHub.COM/Owner/Repo.git?access_token=hidden",
                RemoteUrlSyntax::Https,
                "https://github.com/Owner/Repo",
            ),
            (
                "ssh://git:secret@github.com:22/Owner/Repo.git#ignored",
                RemoteUrlSyntax::Ssh,
                "ssh://github.com/Owner/Repo",
            ),
            (
                "git@GITHUB.com:Owner/Repo.git",
                RemoteUrlSyntax::Scp,
                "github.com:Owner/Repo",
            ),
            (
                "http://github.com:80/OWNER/REPO.git",
                RemoteUrlSyntax::Http,
                "http://github.com/OWNER/REPO",
            ),
            (
                "git+ssh://git@github.com/owner/repo.git",
                RemoteUrlSyntax::Ssh,
                "ssh://github.com/owner/repo",
            ),
            (
                "git://github.com:9418/Owner/REPO.git",
                RemoteUrlSyntax::Git,
                "git://github.com/Owner/REPO",
            ),
        ];
        for (url, syntax, sanitized) in cases {
            let parsed = parse_remote_url(url, root, "fetch").unwrap();
            assert_eq!(parsed.normalized_host, "github.com");
            assert_eq!(parsed.repository_path.to_ascii_lowercase(), "owner/repo");
            assert_eq!(parsed.coordination_key, "github.com/owner/repo");
            assert_eq!(parsed.syntax, syntax);
            assert_eq!(parsed.sanitized_url, sanitized);
            assert!(!parsed.sanitized_url.contains("secret"));
            assert!(!parsed.sanitized_url.contains("token"));
        }
    }

    #[test]
    fn explicit_non_default_ports_remain_part_of_identity() {
        let parsed = parse_remote_url(
            "ssh://git@example.test:2222/team/repo.git",
            Path::new("/repo"),
            "fetch",
        )
        .unwrap();
        assert_eq!(parsed.normalized_host, "example.test:2222");
        assert_eq!(parsed.coordination_key, "example.test:2222/team/repo");
    }

    #[test]
    fn assertions_are_paths_not_urls_or_credentials() {
        assert_eq!(normalize_assertion(" team/repo.git ").unwrap(), "team/repo");
        for assertion in ["https://host/team/repo", "git@host:team/repo", "team:repo"] {
            assert!(normalize_assertion(assertion).is_err(), "{assertion}");
        }
    }

    #[test]
    fn command_options_do_not_hide_the_explicit_remote() {
        let (_root, repo) = configured_repo();
        let target = resolve_remote_command_target(
            &repo,
            &[
                "push".into(),
                "--porcelain".into(),
                "origin".into(),
                "HEAD".into(),
            ],
            Some("Owner/Repo"),
        )
        .unwrap();
        assert_eq!(target.coordination_key, "github.com/owner/repo");
        assert_eq!(target.remote_name, "origin");
        assert_eq!(
            target.evidence.command_selection,
            RemoteCommandSelectionEvidence::ExplicitArgument
        );
        assert_eq!(target.caller_assertion.as_deref(), Some("Owner/Repo"));
    }

    #[test]
    fn push_default_precedence_matches_git_configuration() {
        let (_root, repo) = configured_repo();
        git(
            &repo,
            &["remote", "add", "publish", "git@github.com:Owner/Repo.git"],
        );
        git(&repo, &["config", "remote.pushDefault", "publish"]);

        let target = resolve_remote_command_target(&repo, &["push".into()], None).unwrap();
        assert_eq!(target.remote_name, "publish");
        assert_eq!(
            target.evidence.command_selection,
            RemoteCommandSelectionEvidence::RemotePushDefault
        );
    }

    #[test]
    fn assertion_mismatch_and_direct_url_target_fail_before_execution() {
        let (_root, repo) = configured_repo();
        let mismatch = resolve_remote_command_target(
            &repo,
            &["fetch".into(), "origin".into()],
            Some("Other/Repo"),
        )
        .unwrap_err();
        assert!(matches!(
            mismatch,
            RemoteTargetError::AssertionMismatch { .. }
        ));

        let direct = resolve_remote_command_target(
            &repo,
            &["fetch".into(), "https://github.com/Owner/Repo.git".into()],
            Some("Owner/Repo"),
        )
        .unwrap_err();
        assert!(matches!(
            direct,
            RemoteTargetError::UnknownCommandRemote { .. }
        ));
    }

    #[test]
    fn multiple_push_urls_and_multi_remote_fetch_are_refused() {
        let (_root, repo) = configured_repo();
        git(
            &repo,
            &[
                "config",
                "--add",
                "remote.origin.pushurl",
                "git@github.com:Owner/Repo.git",
            ],
        );
        git(
            &repo,
            &[
                "config",
                "--add",
                "remote.origin.pushurl",
                "ssh://git@github.com/Owner/Repo.git",
            ],
        );
        let ambiguous = resolve_remote_command_target(
            &repo,
            &["push".into(), "origin".into()],
            Some("Owner/Repo"),
        )
        .unwrap_err();
        assert!(matches!(
            ambiguous,
            RemoteTargetError::AmbiguousPushUrls { count: 2, .. }
        ));

        let multiple = resolve_remote_command_target(
            &repo,
            &["fetch".into(), "--all".into()],
            Some("Owner/Repo"),
        )
        .unwrap_err();
        assert!(matches!(
            multiple,
            RemoteTargetError::MultipleCommandRemotes { .. }
        ));
    }
}

#[cfg(test)]
mod exact_object_fetch_tests {
    use super::*;
    #[test]
    fn nonselecting_fetch_options_preserve_exact_remote_selection() {
        let args = [
            "--no-write-fetch-head",
            "--no-tags",
            "--refmap=",
            "--no-auto-gc",
            "--no-recurse-submodules",
            "publication",
            "1234",
        ]
        .map(str::to_string);
        let (remote, evidence) = command_remote_argument("fetch", &args).unwrap();
        assert_eq!(remote.as_deref(), Some("publication"));
        assert_eq!(evidence, RemoteCommandSelectionEvidence::ExplicitArgument);
        let args = [
            "--refmap",
            "",
            "--no-write-fetch-head",
            "publication",
            "1234",
        ]
        .map(str::to_string);
        assert_eq!(
            command_remote_argument("fetch", &args)
                .unwrap()
                .0
                .as_deref(),
            Some("publication")
        );
        let args = ["--not-supported", "publication"].map(str::to_string);
        assert!(command_remote_argument("fetch", &args).is_err());
    }
}
