//! Repository paths named by `.aethyme/**` configuration, checked against the
//! tree (#289).
//!
//! A file move that leaves one of these references behind breaks nothing at
//! the time. A stale `prepare.toml` input fails every *new* session's
//! preparation while every running session keeps its prepared digest, so the
//! breakage surfaces later, for someone with no context for the move.
//! `aethyme deploy verify` names every unresolved reference at once instead.
//!
//! Gate triggers are not checked here: `broker certify` (gate doctor) already
//! reports a gate whose triggers match no tracked path.

use crate::pyjson::{self, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

mod glob;
mod report;
mod sources;
mod tree;

use glob::glob_match;
use glob::is_glob;
use report::check;
use report::read_json;
use report::strings;
use report::unreadable;
use sources::agents_references;
#[cfg(test)]
use sources::markdown_link_targets;
use sources::onboarding_references;
use sources::preparation_references;

pub const PREPARATION_CONFIG_PATH: &str = ".aethyme/prepare.toml";

pub const ONBOARDING_OVERRIDE_PATH: &str = crate::onboarding::ONBOARDING_OVERRIDE_PATH;

pub const AGENTS_OVERRIDE_PATH: &str = ".aethyme/overrides/agents.json";

/// One configured path that does not resolve in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedPathReference {
    /// The configuration file, repository-relative.
    pub file: &'static str,
    /// Where in that file, e.g. `steps[0].inputs[1]`.
    pub key: String,
    /// The path as written.
    pub path: String,
    pub kind: UnresolvedKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedKind {
    /// A concrete path that names nothing in the tree. Fails verification.
    Missing,
    /// A preparation input that exists but is not a regular file, which
    /// preparation refuses. Fails verification.
    NotAFile,
    /// A glob that matches no tracked path. A glob can legitimately match
    /// nothing yet, so this only warns.
    GlobMatchesNothing,
    /// A `generated_paths` entry that is neither tracked nor on disk. Build
    /// output is normally gitignored and may not have been produced yet, so
    /// this only warns.
    GeneratedNotPresent,
    /// The file could not be read or parsed, so its references are unknown.
    /// Fails verification.
    Unreadable,
}

impl UnresolvedKind {
    /// Whether this finding fails `deploy verify`.
    pub fn fails(self) -> bool {
        !matches!(self, Self::GlobMatchesNothing | Self::GeneratedNotPresent)
    }
}

impl std::fmt::Display for UnresolvedPathReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (file, key, path) = (self.file, &self.key, &self.path);
        match self.kind {
            UnresolvedKind::Missing => {
                write!(f, "{file}: {key} {path:?} does not exist in the tree")
            }
            UnresolvedKind::NotAFile => {
                write!(f, "{file}: {key} {path:?} is not a regular file")
            }
            UnresolvedKind::GeneratedNotPresent => write!(
                f,
                "{file}: {key} {path:?} is not in the tree or on disk; generated output may not exist yet"
            ),
            UnresolvedKind::GlobMatchesNothing => {
                write!(f, "{file}: {key} glob {path:?} matches no tracked path")
            }
            UnresolvedKind::Unreadable => write!(f, "{file}: cannot check path references: {path}"),
        }
    }
}

/// Every unresolved repository path named by `.aethyme/prepare.toml`,
/// `.aethyme/overrides/onboarding.json` and `.aethyme/overrides/agents.json`.
///
/// Paths are judged against tracked files, because a fresh session worktree
/// holds exactly those; outside a Git repository, against the filesystem.
pub fn unresolved_path_references(repo: &Path) -> Vec<UnresolvedPathReference> {
    let tree = Tree::load(repo);
    let mut found = Vec::new();
    preparation_references(repo, &tree, &mut found);
    onboarding_references(repo, &tree, &mut found);
    agents_references(repo, &tree, &mut found);
    found
}

/// What a fresh worktree would contain.
struct Tree<'a> {
    repo: &'a Path,
    /// Tracked files, or `None` when the repository is not a Git checkout.
    tracked: Option<BTreeSet<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway Git repository holding `files`, removed on drop.
    struct Fixture(std::path::PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn fixture(files: &[(&str, &str)]) -> Fixture {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "aethyme-path-references-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "init"]);
        Fixture(root)
    }

    const PREPARE: &str = "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"true\"]\ninputs = [\"web/package.json\", \"web/pnpm-lock.yaml\"]\noutputs = [\"web/node_modules/\"]\n";

    const ONBOARDING: &str = r#"{
  "repo": {"manifests": ["web/package.json"]},
  "entrypoints": [{"path": "web/src/main.ts"}],
  "dangerous_paths": [{"path": "infra/"}],
  "caution_zones": [{"path": "**/migrations"}]
}"#;

    const AGENTS: &str = r#"{"maintainer_markdown": "Read [the guide](docs/guide.md#start) and [site](https://example.com)."}"#;

    fn complete() -> Vec<(&'static str, &'static str)> {
        vec![
            (".aethyme/prepare.toml", PREPARE),
            (".aethyme/overrides/onboarding.json", ONBOARDING),
            (".aethyme/overrides/agents.json", AGENTS),
            ("web/package.json", "{}"),
            ("web/pnpm-lock.yaml", ""),
            ("web/src/main.ts", ""),
            ("infra/main.tf", ""),
            ("db/migrations/001.sql", ""),
            ("docs/guide.md", ""),
        ]
    }

    #[test]
    fn a_tree_that_holds_every_reference_passes() {
        let repo = fixture(&complete());
        assert_eq!(unresolved_path_references(&repo.0), []);
    }

    /// The #289 incident: a workspace package was deleted and `prepare.toml`
    /// still listed its manifest. Every reference it left behind is named at
    /// once, with the file and key to fix.
    #[test]
    fn a_moved_package_names_every_reference_it_left_behind() {
        let files: Vec<_> = complete()
            .into_iter()
            .filter(|(path, _)| !path.starts_with("web/") && *path != "docs/guide.md")
            .collect();
        let repo = fixture(&files);
        let found = unresolved_path_references(&repo.0);
        let named: Vec<(&str, &str, &str, UnresolvedKind)> = found
            .iter()
            .map(|r| (r.file, r.key.as_str(), r.path.as_str(), r.kind))
            .collect();
        assert_eq!(
            named,
            [
                (
                    PREPARATION_CONFIG_PATH,
                    "steps[0].inputs[0]",
                    "web/package.json",
                    UnresolvedKind::Missing
                ),
                (
                    PREPARATION_CONFIG_PATH,
                    "steps[0].inputs[1]",
                    "web/pnpm-lock.yaml",
                    UnresolvedKind::Missing
                ),
                (
                    ONBOARDING_OVERRIDE_PATH,
                    "$.repo.manifests[0]",
                    "web/package.json",
                    UnresolvedKind::Missing
                ),
                (
                    ONBOARDING_OVERRIDE_PATH,
                    "$.entrypoints[0].path",
                    "web/src/main.ts",
                    UnresolvedKind::Missing
                ),
                (
                    AGENTS_OVERRIDE_PATH,
                    "$.maintainer_markdown link 1",
                    "docs/guide.md",
                    UnresolvedKind::Missing
                ),
            ]
        );
        assert!(found.iter().all(|r| r.kind.fails()));
        assert_eq!(
            found[0].to_string(),
            ".aethyme/prepare.toml: steps[0].inputs[0] \"web/package.json\" does not exist in the tree"
        );
    }

    /// A glob may match nothing yet; that warns without failing.
    #[test]
    fn a_glob_that_matches_nothing_warns_without_failing() {
        let files: Vec<_> = complete()
            .into_iter()
            .filter(|(path, _)| !path.starts_with("db/"))
            .collect();
        let repo = fixture(&files);
        let found = unresolved_path_references(&repo.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, UnresolvedKind::GlobMatchesNothing);
        assert_eq!(found[0].key, "$.caution_zones[0].path");
        assert!(!found[0].kind.fails());
    }

    /// Preparation hashes inputs as files and refuses a directory, and judges
    /// tracked content, which is what a fresh worktree holds.
    #[test]
    fn a_preparation_input_must_be_a_tracked_file() {
        let mut files = complete();
        files.retain(|(path, _)| *path != "web/pnpm-lock.yaml");
        files.push(("web/pnpm-lock.yaml/inner", ""));
        let repo = fixture(&files);
        std::fs::write(repo.0.join("untracked.txt"), "").unwrap();
        let found = unresolved_path_references(&repo.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, UnresolvedKind::NotAFile);
        assert_eq!(found[0].path, "web/pnpm-lock.yaml");
    }

    /// Build output named in `generated_paths` is normally gitignored: an
    /// untracked one on disk passes, a missing one only warns, while a
    /// missing entrypoint still fails.
    #[test]
    fn generated_paths_need_not_be_tracked() {
        let mut files = complete();
        files.retain(|(path, _)| {
            *path != ".aethyme/overrides/onboarding.json" && *path != "web/src/main.ts"
        });
        files.push((
            ".aethyme/overrides/onboarding.json",
            r#"{"entrypoints": [{"path": "web/src/main.ts"}],
                "generated_paths": [{"path": "dist/"}, {"path": "target"}]}"#,
        ));
        let repo = fixture(&files);
        std::fs::create_dir_all(repo.0.join("target/debug")).unwrap();
        let found = unresolved_path_references(&repo.0);
        let named: Vec<(&str, &str, UnresolvedKind)> = found
            .iter()
            .map(|r| (r.key.as_str(), r.path.as_str(), r.kind))
            .collect();
        assert_eq!(
            named,
            [
                (
                    "$.entrypoints[0].path",
                    "web/src/main.ts",
                    UnresolvedKind::Missing
                ),
                (
                    "$.generated_paths[0].path",
                    "dist/",
                    UnresolvedKind::GeneratedNotPresent
                ),
            ]
        );
        assert!(found[0].kind.fails());
        assert!(!found[1].kind.fails());
        assert!(
            found[1].to_string().contains("may not exist yet"),
            "{}",
            found[1]
        );
    }

    #[test]
    fn an_unparseable_file_fails_rather_than_passing_silently() {
        let mut files = complete();
        files.retain(|(path, _)| *path != ".aethyme/prepare.toml");
        files.push((".aethyme/prepare.toml", "steps = ["));
        let repo = fixture(&files);
        let found = unresolved_path_references(&repo.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, UnresolvedKind::Unreadable);
        assert!(found[0].kind.fails());
    }

    #[test]
    fn globs_match_by_segment() {
        assert!(glob_match("packages/**", "packages/a/b.rs"));
        assert!(glob_match("**/migrations", "db/x/migrations"));
        assert!(glob_match("scripts/pilot-*.jq", "scripts/pilot-report.jq"));
        assert!(!glob_match("scripts/*.jq", "scripts/a/b.jq"));
        assert!(glob_match("src/?.rs", "src/a.rs"));
        assert!(!glob_match("src/?.rs", "src/ab.rs"));
    }

    #[test]
    fn link_targets_skip_urls_and_anchors() {
        let markdown = "See [a](docs/a.md#part), [b](https://x.y), [c](#top), \
                        [d](<docs/d.md> \"title\") and [e](mailto:x@y).";
        assert_eq!(markdown_link_targets(markdown), ["docs/a.md", "docs/d.md"]);
    }
}
