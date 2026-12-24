//! Deterministic repo-onboarding skill generation — byte-parity port of
//! `src/indexing/onboarding.py` (artifact building, skill rendering,
//! override init/validate, freshness, recommendation). The onboarding
//! CLI helpers dispatch here via `repo_cli` since the Phase 3 flip.
//!
//! All JSON is built as ordered [`Value`]s so `json.dumps(..., indent=2)`
//! byte shapes survive the port, including override-injected content.

use crate::pyjson::{self, py_bool, Value};
use crate::util::{py_splitlines, resolve_path};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

mod act_artifact;
mod act_skill;
mod areas;
mod artifact;
mod cautions;
mod classify;
mod commands;
mod entrypoints;
mod freshness;
mod generation;
mod overrides;
mod primary;
mod priority;
mod repo_kind;
mod schema;
mod skill;
mod snapshot;
mod snapshot_files;
mod source_files;
mod targets;
mod workspace;

pub use act_artifact::build_act_starter_artifact;
pub use act_skill::render_act_skill;
use areas::collect_areas;
pub use artifact::build_onboarding_artifact;
use artifact::build_onboarding_artifact_with_overrides;
use cautions::collect_caution_zones;
use cautions::collect_path_controls;
use classify::is_executable_entrypoint;
use classify::is_source_path;
use classify::path_extension;
use classify::path_in_root;
use commands::collect_commands;
use commands::commands_from_compose;
use commands::commands_from_github_actions;
use commands::commands_from_procfile;
use commands::CommandAdder;
use commands::COMPOSE_FILENAMES;
use entrypoints::collect_entrypoints;
use entrypoints::entrypoint_relevance;
use entrypoints::entrypoint_relevance_priority;
use entrypoints::entrypoints_from_compose_file;
use entrypoints::entrypoints_from_package_json;
use entrypoints::entrypoints_from_procfile;
use entrypoints::is_rust_binary_entrypoint;
use entrypoints::rust_executable_name;
use entrypoints::EntrypointAdder;
use entrypoints::EntrypointTuple;
use freshness::mtime_from_metadata;
use freshness::open_regular_file_nofollow;
pub use freshness::override_freshness;
use freshness::read_regular_file_nofollow;
pub use freshness::recommendation_summary;
use freshness::MAX_OVERRIDE_PROOF_BYTES;
use generation::generation_telemetry;
use overrides::apply_overrides;
use overrides::invalid_override;
pub use overrides::json_error_msg;
pub use overrides::load_overrides;
use overrides::load_overrides_from_text;
pub use overrides::override_template;
use overrides::summon_policy;
use overrides::unknown_override_errors;
use overrides::validate_override_text;
pub use overrides::validate_overrides;
use primary::first_command_of_kind;
use primary::primary_commands_map;
use primary::primary_entrypoints_map;
use priority::confidence_rank;
use priority::entrypoint_kind_priority;
use priority::entrypoint_role_priority;
use priority::kind_priority;
use repo_kind::guess_primary_script;
use repo_kind::infer_repo_kind;
use repo_kind::navigation_recipes;
use schema::obj;
use schema::req;
use schema::str_list;
pub use schema::validate_onboarding_schema;
pub use skill::render_onboarding_skill;
use snapshot::canonical_remote_repository_name;
use snapshot::collect_recursive;
use snapshot::hash_source_entry;
use snapshot::is_generated_deploy_path;
use snapshot::path_buf_from_bytes;
use snapshot::path_bytes;
use snapshot::path_file_name;
use snapshot::repository_name;
#[cfg(test)]
use snapshot::repository_name_from_remote_url;
use snapshot::run_git;
use snapshot::run_git_bytes;
use snapshot::snapshot_metadata;
use snapshot_files::parse_git_paths_z;
use snapshot_files::OnboardingFileSnapshot;
use source_files::load_json_file;
use source_files::read_text;
pub use targets::expected_onboarding_files;
use targets::expected_onboarding_files_with_overrides;
pub(crate) use targets::ONBOARDING_TARGETS;
use workspace::file_name;
use workspace::has_manifest;
use workspace::is_descendant_root;
use workspace::is_within_root;
use workspace::join_repo_path;
use workspace::lockfile_matches;
use workspace::manifest_candidate;
use workspace::nearest_ancestor_root;
use workspace::normalized_path_components;
use workspace::parent_path;
use workspace::path_depth;
use workspace::tracked_workflow_text;
use workspace::workspace_commands;
use workspace::workspace_relative_member;
use workspace::workspace_value;
use workspace::ManifestCandidate;
use workspace::WorkspaceCommand;
use workspace::WorkspaceDescriptor;
use workspace::WorkspaceEvidence;
use workspace::WorkspaceInventory;
use workspace::WorkspaceManifestKind;
use workspace::LOCKFILE_NAMES;
use workspace::MANIFEST_NAMES;

pub const ONBOARDING_JSON_PATH: &str = ".aethyme/generated/onboarding.json";

pub const ACT_STARTER_JSON_PATH: &str = ".aethyme/generated/act-starter.json";

pub const ONBOARDING_CLAUDE_PATH: &str = ".claude/skills/repo-onboarding/SKILL.md";

pub const ONBOARDING_CODEX_PATH: &str = ".codex/skills/repo-onboarding/SKILL.md";

pub const ACT_CLAUDE_PATH: &str = ".claude/skills/repo-act/SKILL.md";

pub const ACT_CODEX_PATH: &str = ".codex/skills/repo-act/SKILL.md";

pub const ONBOARDING_OVERRIDE_PATH: &str = ".aethyme/overrides/onboarding.json";

pub const ONBOARDING_SCHEMA_V1: &str = "aethyme-onboarding-v1";

pub const ONBOARDING_SCHEMA_V2: &str = "aethyme-onboarding-v2";

#[cfg(test)]
mod tests {
    #[test]
    fn directory_walk_is_complete_and_does_not_follow_links() {
        let root = std::env::temp_dir().join(format!("onboarding-depth-{}", std::process::id()));
        let mut path = root.clone();
        for _ in 0..64 {
            path.push("d");
        }
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("end"), "fixture").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, path.join("link")).unwrap();
        let mut seen = Vec::new();
        super::collect_recursive(&root, &mut seen).unwrap();
        assert_eq!(seen.len(), 65 + usize::from(cfg!(unix)));
        assert!(seen.contains(&path.join("end")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    use super::*;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn write_override_newer_than_generated(repo: &Path, content: &str) -> std::time::SystemTime {
        let generated_mtime = [ONBOARDING_JSON_PATH, ACT_STARTER_JSON_PATH]
            .into_iter()
            .map(|relative| {
                std::fs::metadata(repo.join(relative))
                    .unwrap()
                    .modified()
                    .unwrap()
            })
            .max()
            .unwrap();
        let override_mtime = generated_mtime + std::time::Duration::from_secs(5);
        let override_path = repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&override_path, content);
        std::fs::File::options()
            .write(true)
            .open(override_path)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        override_mtime
    }

    #[test]
    fn path_projection_matches_generated_onboarding_pairs() {
        let repo = fixture_repo("path-projection");
        let files = expected_onboarding_files(&repo).unwrap();
        let paths: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ONBOARDING_TARGETS);
        for (path, contents) in &files {
            match path.as_str() {
                ONBOARDING_JSON_PATH | ACT_STARTER_JSON_PATH => {
                    assert!(pyjson::loads(contents).unwrap().is_object());
                }
                ONBOARDING_CLAUDE_PATH | ONBOARDING_CODEX_PATH => {
                    assert!(contents.contains("name: repo-onboarding"))
                }
                ACT_CLAUDE_PATH | ACT_CODEX_PATH => assert!(contents.contains("name: repo-act")),
                other => panic!("unexpected target {other}"),
            }
        }
        std::fs::remove_dir_all(repo).unwrap();
    }

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-onboarding-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn committed_git_repo(tag: &str) -> PathBuf {
        let repo = fixture_repo(tag);
        git(&repo, &["init"]);
        git(&repo, &["config", "user.name", "Aethyme Tests"]);
        git(&repo, &["config", "user.email", "aethyme@example.test"]);
        write(&repo.join("README.md"), "fixture\n");
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", "test: initialize fixture"]);
        repo
    }

    fn linked_worktree(repo: &Path, tag: &str) -> PathBuf {
        let worktree = repo.with_file_name(format!(
            "aethyme-enhance-session-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&worktree);
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            repo,
            &[
                "worktree",
                "add",
                "-b",
                &format!("test/{tag}"),
                &worktree_arg,
            ],
        );
        worktree
    }

    fn linked_worktree_at(repo: &Path, worktree: &Path) {
        let _ = std::fs::remove_dir_all(worktree);
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            repo,
            &["worktree", "add", "--detach", &worktree_arg, "HEAD"],
        );
    }

    fn commit_all(repo: &Path, message: &str) {
        git(repo, &["add", "--all"]);
        git(repo, &["commit", "-m", message]);
    }

    fn value_strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(Value::py_str)
            .collect()
    }

    fn artifact_paths(artifact: &Value, key: &str) -> Vec<String> {
        artifact
            .get(key)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.get("path").map(Value::py_str))
            .collect()
    }

    #[test]
    fn tracked_path_parser_is_nul_safe() {
        assert_eq!(
            parse_git_paths_z(b"src/main.rs\0misc\nnode_modules/pkg.js\0tab\tname.txt\0"),
            vec!["src/main.rs", "misc\nnode_modules/pkg.js", "tab\tname.txt"]
        );
    }

    #[test]
    fn tracked_snapshot_does_not_split_newlines_inside_git_paths() {
        let repo = committed_git_repo("nul-safe-paths");
        let unusual_path = "misc\nnode_modules/package/index.js";
        write(&repo.join(unusual_path), "module.exports = {};\n");
        git(&repo, &["add", unusual_path]);

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        assert!(snapshot.contains_file(unusual_path));
        assert!(!snapshot.contains_directory("node_modules"));
        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert!(!artifact_paths(&artifact, "caution_zones").contains(&"node_modules".to_string()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_name_parses_common_remote_url_forms() {
        for (url, expected) in [
            ("https://github.com/example/alpha.git", "alpha"),
            ("ssh://git@github.com/example/bravo.git", "bravo"),
            ("git@github.com:example/charlie.git", "charlie"),
            ("/srv/git/delta.git", "delta"),
            ("file:///srv/git/echo.git/", "echo"),
        ] {
            assert_eq!(
                repository_name_from_remote_url(url).as_deref(),
                Some(expected),
                "remote URL: {url}"
            );
        }
    }

    #[test]
    fn repository_name_uses_canonical_remote_from_a_linked_worktree() {
        let repo = committed_git_repo("remote-primary");
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:Example/Canonical-Repository.git",
            ],
        );
        let worktree = linked_worktree(&repo, "remote-derived-name");

        let artifact = build_onboarding_artifact(&worktree).unwrap();
        assert_eq!(
            artifact.get("repo").unwrap().get("name").unwrap().as_str(),
            Some("Canonical-Repository")
        );
        assert!(render_onboarding_skill(&artifact)
            .unwrap()
            .contains("# Repo Onboarding: Canonical-Repository\n"));

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_name_without_remote_uses_primary_worktree() {
        let repo = committed_git_repo("canonical-primary");
        let expected = repo.file_name().unwrap().to_string_lossy().into_owned();
        let worktree = linked_worktree(&repo, "must-not-be-used");

        let artifact = build_onboarding_artifact(&worktree).unwrap();
        assert_eq!(
            artifact.get("repo").unwrap().get("name").unwrap().as_str(),
            Some(expected.as_str())
        );

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_surfaces_use_only_tracked_paths() {
        let repo = committed_git_repo("tracked-surfaces");
        write(
            &repo.join(".gitignore"),
            "node_modules/\nbuild/\ntarget/\ndist/\n",
        );
        write(&repo.join("src/main.ts"), "export const main = true;\n");
        write(&repo.join("tests/main.test.ts"), "export {};\n");
        write(&repo.join("migrations/001.sql"), "select 1;\n");
        write(
            &repo.join("package.json"),
            r#"{"main":"dist/index.js","scripts":{"start":"node dist/index.js"}}"#,
        );
        git(
            &repo,
            &[
                "add",
                ".gitignore",
                "src/main.ts",
                "tests/main.test.ts",
                "migrations/001.sql",
                "package.json",
            ],
        );

        write(&repo.join("app.py"), "print('untracked')\n");
        write(&repo.join("dist/index.js"), "console.log('ignored');\n");
        write(&repo.join("build/generated.js"), "generated\n");
        write(&repo.join("target/debug/local"), "local\n");
        write(
            &repo.join("node_modules/local-dependency/index.js"),
            "module.exports = {};\n",
        );

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let areas = artifact_paths(&artifact, "areas");
        assert!(areas.contains(&"src".to_string()));
        assert!(areas.contains(&"tests".to_string()));
        for excluded in ["node_modules", "build", "target", "dist"] {
            assert!(!areas.contains(&excluded.to_string()), "area: {excluded}");
        }

        let entrypoints = artifact_paths(&artifact, "entrypoints");
        assert!(entrypoints.contains(&"src/main.ts".to_string()));
        assert!(entrypoints.contains(&"tests".to_string()));
        assert!(entrypoints.contains(&"package.json:scripts.start".to_string()));
        assert!(!entrypoints.contains(&"app.py".to_string()));
        assert!(!entrypoints.contains(&"dist/index.js".to_string()));

        let caution = artifact_paths(&artifact, "caution_zones");
        assert!(caution.contains(&"migrations".to_string()));
        for excluded in ["node_modules", "build", "target", "dist"] {
            assert!(
                !caution.contains(&excluded.to_string()),
                "caution: {excluded}"
            );
        }

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_is_identical_across_linked_worktree_names() {
        let repo = committed_git_repo("stable-across-worktrees");
        let worktree = linked_worktree(&repo, "different-directory-name");

        assert_eq!(
            expected_onboarding_files(&repo).unwrap(),
            expected_onboarding_files(&worktree).unwrap()
        );

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_is_identical_across_same_named_linked_worktrees() {
        let repo = committed_git_repo("same-name-source");
        let parent = repo.with_file_name(format!(
            "aethyme-enhance-same-name-parent-{}",
            std::process::id()
        ));
        let first = parent.join("first").join("workspace");
        let second = parent.join("second").join("workspace");
        linked_worktree_at(&repo, &first);
        linked_worktree_at(&repo, &second);

        assert_eq!(
            expected_onboarding_files(&first).unwrap(),
            expected_onboarding_files(&second).unwrap()
        );

        std::fs::remove_dir_all(&first).unwrap();
        std::fs::remove_dir_all(&second).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn nested_cargo_workspace_is_discovered_without_a_root_manifest() {
        let repo = committed_git_repo("nested-cargo-workspace");
        write(
            &repo.join("products/tool/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for (name, source) in [("router", "fn main() {}\n"), ("engine", "fn main() {}\n")] {
            write(
                &repo.join(format!("products/tool/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            );
            write(
                &repo.join(format!("products/tool/crates/{name}/src/main.rs")),
                source,
            );
        }
        commit_all(&repo, "test: add nested cargo workspace");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        assert!(value_strings(repo_facts.get("languages").unwrap()).contains(&"rust".into()));
        assert!(value_strings(repo_facts.get("manifests").unwrap())
            .contains(&"products/tool/Cargo.toml".into()));
        assert_eq!(
            artifact
                .get("primary_workspace")
                .unwrap()
                .get("root")
                .unwrap()
                .as_str(),
            Some("products/tool")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn mixed_monorepo_keeps_specialized_python_commands_out_of_primary_test() {
        let repo = committed_git_repo("mixed-workspaces");
        write(
            &repo.join("packages/product/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for name in ["router", "engine"] {
            write(
                &repo.join(format!("packages/product/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            );
            write(
                &repo.join(format!("packages/product/crates/{name}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        write(
            &repo.join("packages/evaluation/pyproject.toml"),
            "[project]\nname = \"evaluation\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("packages/evaluation/tests/test_eval.py"),
            "def test_ok(): assert True\n",
        );
        write(
            &repo.join("packages/product/Cargo.lock"),
            "# fixture lock\n",
        );
        write(
            &repo.join("packages/evaluation/uv.lock"),
            "# fixture lock\n",
        );
        write(
            &repo.join(".github/workflows/test.yml"),
            "jobs:\n  test:\n    steps:\n      - run: cargo test --manifest-path packages/product/Cargo.toml --workspace\n      - run: pytest packages/evaluation\n",
        );
        commit_all(&repo, "test: add mixed workspace fixture");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(
            artifact
                .get("repo")
                .unwrap()
                .get("package_manager")
                .unwrap()
                .as_str(),
            Some("cargo")
        );
        assert_eq!(
            artifact
                .get("primary_commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("cargo test --manifest-path packages/product/Cargo.toml --workspace")
        );
        let commands = artifact.get("commands").unwrap().as_array().unwrap();
        assert!(commands.iter().any(|command| {
            command.get("command").unwrap().as_str() == Some("python -m pytest packages/evaluation")
                && command.get("workspace_root").unwrap().as_str() == Some("packages/evaluation")
        }));
        assert_ne!(
            artifact
                .get("primary_commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("pytest")
        );
        let workspaces = artifact.get("workspaces").unwrap().as_array().unwrap();
        assert!(workspaces.iter().any(|workspace| {
            workspace.get("root").unwrap().as_str() == Some("packages/product")
                && value_strings(workspace.get("lockfiles").unwrap())
                    .contains(&"packages/product/Cargo.lock".into())
        }));
        assert!(workspaces.iter().any(|workspace| {
            workspace.get("root").unwrap().as_str() == Some("packages/evaluation")
                && value_strings(workspace.get("lockfiles").unwrap())
                    .contains(&"packages/evaluation/uv.lock".into())
        }));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn stale_supporting_manifest_cannot_invent_product_facts() {
        let repo = committed_git_repo("stale-supporting-manifest");
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:example/Aethyme.git",
            ],
        );
        write(
            &repo.join("packages/aethyme/package.json"),
            r#"{"scripts":{"test":"python3 -m pytest tests/ -v","lint":"ruff check src/"}}"#,
        );
        write(
            &repo.join("packages/aethyme/rust/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/helper\"]\nresolver = \"2\"\n",
        );
        for (member, package) in [("router", "aethyme"), ("helper", "broker-cli-shim")] {
            write(
                &repo.join(format!("packages/aethyme/rust/crates/{member}/Cargo.toml")),
                &format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
                ),
            );
            write(
                &repo.join(format!("packages/aethyme/rust/crates/{member}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        commit_all(&repo, "test: add product and stale supporting manifest");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            value_strings(repo_facts.get("languages").unwrap()),
            vec!["rust"]
        );
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        let commands = artifact.get("commands").unwrap().as_array().unwrap();
        assert!(!commands.iter().any(|command| command
            .get("command")
            .unwrap()
            .py_str()
            .contains("pytest")));
        assert!(artifact
            .get("primary_commands")
            .unwrap()
            .get("lint")
            .is_none());
        assert_eq!(
            artifact
                .get("primary_entrypoints")
                .unwrap()
                .get("cli")
                .unwrap()
                .get("executable_name")
                .unwrap()
                .as_str(),
            Some("aethyme")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn ignored_and_untracked_manifests_never_enter_workspace_inventory() {
        let repo = committed_git_repo("tracked-workspace-inventory");
        write(
            &repo.join(".gitignore"),
            "node_modules/\ntarget/\n.venv/\nlocal/\n",
        );
        write(
            &repo.join("packages/kept/Cargo.toml"),
            "[package]\nname = \"kept\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("packages/kept/src/lib.rs"), "pub fn kept() {}\n");
        commit_all(&repo, "test: add tracked workspace");
        write(&repo.join("package.json"), "{}\n");
        write(&repo.join("node_modules/pkg/package.json"), "{}\n");
        write(&repo.join("target/Cargo.toml"), "[workspace]\n");
        write(
            &repo.join(".venv/pyproject.toml"),
            "[project]\nname='ignored'\n",
        );
        write(&repo.join("local/go.mod"), "module untracked\n");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        let roots = inventory
            .workspaces
            .iter()
            .map(|workspace| workspace.root.as_str())
            .collect::<Vec<_>>();
        assert_eq!(roots, vec!["packages/kept"]);
        assert_eq!(inventory.manifests, vec!["packages/kept/Cargo.toml"]);

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_inventory_types_nested_members_locks_commands_and_evidence() {
        let repo = committed_git_repo("typed-workspace-inventory");
        write(
            &repo.join("products/tool/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\"]\nresolver = \"2\"\n",
        );
        write(
            &repo.join("products/tool/crates/router/Cargo.toml"),
            "[package]\nname = \"router\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("products/tool/crates/router/src/main.rs"),
            "fn main() {}\n",
        );
        write(&repo.join("products/tool/Cargo.lock"), "# fixture lock\n");
        write(
            &repo.join(".github/workflows/test.yml"),
            "steps:\n  - run: cargo test --manifest-path products/tool/Cargo.toml --workspace\n",
        );
        commit_all(&repo, "test: add typed workspace fixture");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.workspaces.len(), 1);
        let workspace = &inventory.workspaces[0];
        assert_eq!(workspace.root, "products/tool");
        assert_eq!(workspace.manifest_path, "products/tool/Cargo.toml");
        assert_eq!(workspace.manifest_kind, WorkspaceManifestKind::Cargo);
        assert_eq!(workspace.package_manager, "cargo");
        assert_eq!(workspace.languages, vec!["rust"]);
        assert_eq!(workspace.members, vec!["products/tool/crates/router"]);
        assert_eq!(workspace.lockfiles, vec!["products/tool/Cargo.lock"]);
        assert!(workspace.declares_workspace);
        assert_eq!(workspace.source_file_count, 1);
        assert_eq!(workspace.executable_entrypoint_count, 1);
        assert_eq!(workspace.ci_mention_count, 1);
        assert!(workspace.candidate_commands.iter().any(|command| {
            command.kind == "fast_test"
                && command.command
                    == "cargo test --manifest-path products/tool/Cargo.toml --workspace"
                && command.source == "products/tool/Cargo.toml"
                && command.confidence == "high"
        }));
        assert!(workspace.evidence.iter().any(|evidence| {
            evidence.kind == "tracked_manifest"
                && evidence.detail == "products/tool/Cargo.toml"
                && evidence.confidence == "high"
        }));
        assert_eq!(workspace.confidence, "high");

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_inventory_excludes_cargo_excluded_members_but_keeps_manifests() {
        let repo = committed_git_repo("cargo-workspace-excluded-vendor");
        let workspace_root = repo.join("packages/aethyme/rust");
        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep", "vendor/explicit"]
exclude = ["vendor/explicit", "vendor/ignored-*"]
resolver = "2"
"#,
        );
        write(
            &workspace_root.join("crates/keep/Cargo.toml"),
            r#"[package]
name = "keep"
version = "0.1.0"

[dependencies]
explicit = { path = "../../vendor/explicit" }
ignored-helper = { path = "../../vendor/ignored-helper" }
libsqlite3-sys = { path = "../../vendor/libsqlite3-sys-0.30.1" }
keep-sub = { path = "sub" }
vendor-other = { path = "../../vendor-other" }
"#,
        );
        write(
            &workspace_root.join("crates/keep/sub/Cargo.toml"),
            "[package]\nname = \"keep-sub\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/explicit/Cargo.toml"),
            "[package]\nname = \"explicit\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/libsqlite3-sys-0.30.1/Cargo.toml"),
            "[package]\nname = \"libsqlite3-sys\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/ignored-helper/Cargo.toml"),
            "[package]\nname = \"ignored-helper\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor-other/Cargo.toml"),
            "[package]\nname = \"vendor-other\"\nversion = \"0.1.0\"\n",
        );
        commit_all(&repo, "test: add Cargo workspace exclusions");

        let discover_inventory = || {
            let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
            let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
            assert_eq!(inventory.workspaces.len(), 1);
            (inventory.workspaces[0].members.clone(), inventory.manifests)
        };
        let (members, manifests) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );
        for manifest in [
            "packages/aethyme/rust/Cargo.toml",
            "packages/aethyme/rust/crates/keep/Cargo.toml",
            "packages/aethyme/rust/crates/keep/sub/Cargo.toml",
            "packages/aethyme/rust/vendor-other/Cargo.toml",
            "packages/aethyme/rust/vendor/explicit/Cargo.toml",
            "packages/aethyme/rust/vendor/ignored-helper/Cargo.toml",
            "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1/Cargo.toml",
        ] {
            assert!(manifests.contains(&manifest.to_string()));
        }

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["vendor/libsqlite3-sys-0.30.1", "vendor/ignored-helper"]
resolver = "2"
"#,
        );
        let (members, manifests) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
            ]
        );
        assert!(manifests.contains(
            &"packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1/Cargo.toml".to_string()
        ));
        assert!(manifests
            .contains(&"packages/aethyme/rust/vendor/ignored-helper/Cargo.toml".to_string()));

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["crates"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["./vendor"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["./vendor/../vendor"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["."]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert!(members.is_empty());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn primary_workspace_ranking_uses_structure_ci_entrypoints_and_source_footprint() {
        let repo = committed_git_repo("rank-workspaces");
        write(
            &repo.join("packages/product/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for name in ["router", "engine"] {
            write(
                &repo.join(format!("packages/product/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
            );
            write(
                &repo.join(format!("packages/product/crates/{name}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        write(
            &repo.join("packages/evaluation/pyproject.toml"),
            "[project]\nname = \"evaluation\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("packages/evaluation/test_eval.py"),
            "def test_ok(): assert True\n",
        );
        write(
            &repo.join(".github/workflows/test.yml"),
            "steps:\n  - run: cargo test --manifest-path packages/product/Cargo.toml --workspace\n",
        );
        commit_all(&repo, "test: add ranked workspaces");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.primary().unwrap().root, "packages/product");
        assert_eq!(inventory.languages_primary_first(), vec!["rust", "python"]);
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        assert_eq!(
            value_strings(repo_facts.get("languages").unwrap()),
            vec!["rust", "python"]
        );
        assert_eq!(
            value_strings(repo_facts.get("manifests").unwrap()),
            vec![
                "packages/evaluation/pyproject.toml".to_string(),
                "packages/product/Cargo.toml".to_string(),
                "packages/product/crates/engine/Cargo.toml".to_string(),
                "packages/product/crates/router/Cargo.toml".to_string(),
            ]
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_root_manifest_outranks_nested_workspace() {
        let repo = committed_git_repo("rank-root-manifest");
        write(
            &repo.join("pyproject.toml"),
            "[project]\nname = \"root-product\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("src/main.py"), "print('root')\n");
        write(
            &repo.join("tools/helper/Cargo.toml"),
            "[workspace]\nmembers = [\"cli\"]\n",
        );
        write(
            &repo.join("tools/helper/cli/Cargo.toml"),
            "[package]\nname = \"helper\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("tools/helper/cli/src/main.rs"), "fn main() {}\n");
        commit_all(&repo, "test: add root and nested workspaces");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.primary().unwrap().root, ".");
        assert_eq!(inventory.primary().unwrap().package_manager, "python");

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn source_digest_tracks_bytes_not_only_dirty_path_names() {
        let repo = committed_git_repo("content-digest");
        write(&repo.join("README.md"), "first dirty contents\n");
        let first = build_onboarding_artifact(&repo).unwrap();
        write(&repo.join("README.md"), "second dirty content\n");
        let second = build_onboarding_artifact(&repo).unwrap();

        assert_ne!(
            first
                .get("freshness")
                .unwrap()
                .get("source_digest")
                .unwrap(),
            second
                .get("freshness")
                .unwrap()
                .get("source_digest")
                .unwrap()
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn generated_outputs_and_commit_identity_do_not_invalidate_onboarding() {
        let repo = committed_git_repo("stable-after-commit");
        crate::deploy::deploy(&repo, true).unwrap();
        // Deployment intentionally adds README guidance, which is source input.
        // Committing that updated source and the generated outputs must not
        // change the onboarding derived from those same bytes.
        let expected = expected_onboarding_files(&repo).unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "-m", "docs: generate onboarding"]);

        assert_eq!(expected_onboarding_files(&repo).unwrap(), expected);
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let freshness = artifact.get("freshness").unwrap();
        assert_eq!(freshness.get("source_commit"), Some(&Value::Null));
        assert!(freshness.get("generated_at").is_none());
        assert!(freshness.get("snapshot_key").is_none());
        assert!(freshness.get("repo_dirty").is_none());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn renderer_keeps_optional_source_commit_as_informational_provenance() {
        let repo = committed_git_repo("optional-source-commit");
        let mut artifact = build_onboarding_artifact(&repo).unwrap();
        let mut freshness = artifact.get("freshness").unwrap().clone();
        freshness.set("source_commit", Value::str("0123456789abcdef"));
        artifact.set("freshness", freshness);

        let rendered = render_onboarding_skill(&artifact).unwrap();
        assert!(rendered.contains("- Source commit: `0123456789abcdef`"));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn rebase_with_the_same_tracked_contents_keeps_onboarding_unchanged() {
        let repo = committed_git_repo("rebase-independent");
        git(&repo, &["checkout", "-b", "topic"]);
        git(&repo, &["commit", "--allow-empty", "-m", "test: topic"]);
        let before = expected_onboarding_files(&repo).unwrap();

        git(&repo, &["checkout", "-b", "upstream", "HEAD~1"]);
        git(&repo, &["commit", "--allow-empty", "-m", "test: upstream"]);
        git(&repo, &["checkout", "topic"]);
        git(&repo, &["rebase", "upstream"]);

        assert_eq!(expected_onboarding_files(&repo).unwrap(), before);

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_overrides_can_opt_in_untracked_generated_surfaces() {
        let repo = committed_git_repo("override-local-surface");
        write(&repo.join(".gitignore"), "generated/\n");
        write(&repo.join("generated/local-service.ts"), "export {};\n");
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{
  "areas": [{"path": "generated", "role": "generated_or_vendor", "reason": "maintainer-approved local generator output", "confidence": "high"}],
  "entrypoints": [{"path": "generated/local-service.ts", "kind": "file", "role": "app", "reason": "maintainer-approved local service", "confidence": "high"}],
  "caution_zones": [{"path": "generated", "reason": "intentional local generated area"}]
}"#,
        );
        git(&repo, &["add", ".gitignore", ONBOARDING_OVERRIDE_PATH]);

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(artifact_paths(&artifact, "areas"), vec!["generated"]);
        assert_eq!(
            artifact_paths(&artifact, "entrypoints"),
            vec!["generated/local-service.ts"]
        );
        assert_eq!(
            artifact
                .get("primary_entrypoints")
                .unwrap()
                .get("app")
                .unwrap()
                .get("path")
                .unwrap()
                .as_str(),
            Some("generated/local-service.ts")
        );
        assert_eq!(
            artifact_paths(&artifact, "caution_zones"),
            vec!["generated"]
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn bare_repo_artifact_matches_python_shapes() {
        let repo = fixture_repo("bare");
        write(
            &repo.join("README.md"),
            "# Fixture Repo\n\nEnhance target.\n",
        );
        write(&repo.join("src/main.py"), "def entry():\n    return 1\n");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let json = pyjson::dumps_indent2(&artifact);
        assert!(json.contains("\"schema_version\": \"aethyme-onboarding-v2\""));
        assert!(json.contains("\"kind\": \"repository\""));
        assert!(json.contains("\"package_manager\": \"unknown\""));
        // Entrypoint detection: src/main.py as app entrypoint.
        assert!(json.contains("\"path\": \"src/main.py\""));
        assert!(json.contains("conventional source application entrypoint"));
        // Areas: src as source.
        assert!(json.contains("\"role\": \"source\""));
        // No manifests → empty lists render as [].
        assert!(json.contains("\"commands\": [],"));
        assert!(json.contains("\"generator\": \"deterministic\""));

        let act = build_act_starter_artifact(&artifact).unwrap();
        let act_json = pyjson::dumps_indent2(&act);
        assert!(act_json.contains("\"fast_test\": null"));
        assert!(act_json.contains("\"derived_from\": \".aethyme/generated/onboarding.json\""));

        let skill = render_onboarding_skill(&artifact).unwrap();
        assert!(skill.contains("# Repo Onboarding:"));
        assert!(skill.contains("- Languages: `unknown`"));
        assert!(skill.contains("- Source digest: `"));

        let act_skill = render_act_skill(&act).unwrap();
        assert!(act_skill.contains("# Repo Act:"));
        assert!(act_skill.contains("## Useful Commands"));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn overrides_replace_lists_and_append_notes() {
        let repo = fixture_repo("overrides");
        write(&repo.join("README.md"), "readme\n");
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": ["Use sandbox creds"], "commands": [{"kind": "test", "command": "./t.sh", "source": "manual-override", "confidence": "high"}]}"#,
        );

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let json = pyjson::dumps_indent2(&artifact);
        assert!(json.contains("\"command\": \"./t.sh\""));
        // notes land after freshness, before telemetry (insertion order).
        let notes_pos = json
            .find("\"notes\": [\n    \"Use sandbox creds\"")
            .unwrap();
        let freshness_pos = json.find("\"freshness\"").unwrap();
        let telemetry_pos = json.find("\"telemetry\"").unwrap();
        assert!(freshness_pos < notes_pos && notes_pos < telemetry_pos);
        assert!(json.contains("\"overrides_applied\": true"));
        assert!(json.contains("\"override_source\": \".aethyme/overrides/onboarding.json\""));

        // Act starter picks the override "test" command as fast_test.
        let act = build_act_starter_artifact(&artifact).unwrap();
        assert_eq!(
            act.get("commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("./t.sh")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn v1_artifacts_remain_readable_during_v2_migration() {
        let repo = committed_git_repo("v1-readable");
        let mut artifact = build_onboarding_artifact(&repo).unwrap();
        artifact.set("schema_version", Value::str(ONBOARDING_SCHEMA_V1));
        artifact.remove("workspaces");
        artifact.remove("primary_workspace");
        artifact.remove("generated_paths");
        artifact.remove("dangerous_paths");
        if let Some(repo_facts) = artifact.get("repo").cloned() {
            let mut repo_facts = repo_facts;
            repo_facts.remove("primary_language");
            artifact.set("repo", repo_facts);
        }

        validate_onboarding_schema(&artifact).unwrap();
        build_act_starter_artifact(&artifact).unwrap();
        let rendered = render_onboarding_skill(&artifact).unwrap();
        assert!(!rendered.contains("## Workspaces"));
        assert!(!rendered.contains("## Generated and Dangerous Paths"));

        artifact.set("schema_version", Value::str("aethyme-onboarding-v99"));
        assert!(validate_onboarding_schema(&artifact).is_err());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_entrypoints_publish_executable_names() {
        let repo = committed_git_repo("workspace-entrypoints");
        write(
            &repo.join("product/Cargo.toml"),
            "[workspace]\nmembers = [\"router\", \"engine\"]\n",
        );
        write(
            &repo.join("product/router/Cargo.toml"),
            "[package]\nname = \"router-package\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"aethyme\"\npath = \"src/main.rs\"\n",
        );
        write(&repo.join("product/router/src/main.rs"), "fn main() {}\n");
        write(
            &repo.join("product/engine/Cargo.toml"),
            "[package]\nname = \"engine-package\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"aethyme-engine-cli\"\npath = \"src/bin/aethyme-engine-cli.rs\"\n",
        );
        write(
            &repo.join("product/engine/src/bin/aethyme-engine-cli.rs"),
            "fn main() {}\n",
        );
        commit_all(&repo, "test: add workspace binaries");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let entrypoints = artifact.get("entrypoints").unwrap().as_array().unwrap();
        let names = entrypoints
            .iter()
            .filter_map(|entrypoint| entrypoint.get("executable_name"))
            .map(Value::py_str)
            .collect::<Vec<_>>();
        assert!(names.contains(&"aethyme".into()));
        assert!(names.contains(&"aethyme-engine-cli".into()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn v2_artifact_exposes_tracked_generated_and_dangerous_paths() {
        let repo = committed_git_repo("path-controls");
        write(&repo.join(".aethyme/generated/context.json"), "{}\n");
        write(
            &repo.join(".aethyme/gates.toml"),
            "[[gate]]\nname='test'\ncommand='true'\n",
        );
        write(&repo.join(".github/workflows/test.yml"), "jobs: {}\n");
        write(&repo.join("services/api/migrations/001.sql"), "select 1;\n");
        write(
            &repo.join("packages/lib/generated/client.rs"),
            "// generated\n",
        );
        commit_all(&repo, "test: add controlled paths");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(
            artifact.get("schema_version").unwrap().as_str(),
            Some(ONBOARDING_SCHEMA_V2)
        );
        let generated = artifact_paths(&artifact, "generated_paths");
        assert!(generated.contains(&".aethyme/generated".into()));
        assert!(generated.contains(&"packages/lib/generated".into()));
        let dangerous = artifact_paths(&artifact, "dangerous_paths");
        assert!(dangerous.contains(&".aethyme/gates.toml".into()));
        assert!(dangerous.contains(&".github/workflows".into()));
        assert!(dangerous.contains(&"services/api/migrations".into()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn override_template_matches_python_dumps_shape() {
        let json = pyjson::dumps_indent2(&override_template());
        assert!(json.starts_with("{\n  \"repo\": {\n    \"kind\": \"service\"\n  },"));
        assert!(json.contains("\"command\": \"./scripts/test-fast.sh\""));
        assert!(json.contains("\"Use sandbox credentials from 1Password.\""));
        assert!(json.contains("\"skip_when\": [\n      \"single known file\"\n    ]"));
    }

    #[test]
    fn override_freshness_accepts_unchanged_act_after_valid_regeneration() {
        let repo = committed_git_repo("freshness-unchanged-act");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();

        let act_path = repo.join(ACT_STARTER_JSON_PATH);
        let act_before = std::fs::read(&act_path).unwrap();
        let act_mtime_before = std::fs::metadata(&act_path).unwrap().modified().unwrap();
        let override_mtime =
            write_override_newer_than_generated(&repo, r#"{"notes": ["A maintainer note"]}"#);

        let actions = crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ONBOARDING_JSON_PATH)
                .unwrap()
                .action,
            "updated"
        );
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ACT_STARTER_JSON_PATH)
                .unwrap()
                .action,
            "unchanged"
        );
        assert_eq!(std::fs::read(&act_path).unwrap(), act_before);
        assert_eq!(
            std::fs::metadata(&act_path).unwrap().modified().unwrap(),
            act_mtime_before
        );
        assert!(act_mtime_before < override_mtime);

        let freshness = override_freshness(&repo);
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(false))
        );
        assert_eq!(freshness.get("stale_targets"), Some(&Value::Array(vec![])));

        // A backdated content change must remain stale even though the
        // generated content would otherwise prove the unchanged case fresh.
        write(&act_path, "not the current act artifact\n");
        std::fs::File::options()
            .write(true)
            .open(&act_path)
            .unwrap()
            .set_modified(act_mtime_before)
            .unwrap();
        let freshness = override_freshness(&repo);
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            freshness.get("stale_targets"),
            Some(&Value::Array(vec![Value::str("act")]))
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn override_freshness_rejects_content_waiver_for_invalid_override() {
        let repo = committed_git_repo("freshness-invalid-override");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();

        let act_path = repo.join(ACT_STARTER_JSON_PATH);
        let act_before = std::fs::read(&act_path).unwrap();
        let act_mtime_before = std::fs::metadata(&act_path).unwrap().modified().unwrap();
        write_override_newer_than_generated(&repo, r#"{"notes": 3}"#);
        assert_eq!(
            validate_overrides(&repo).get("ok"),
            Some(&Value::Bool(false))
        );

        let actions = crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ACT_STARTER_JSON_PATH)
                .unwrap()
                .action,
            "unchanged"
        );
        assert_eq!(std::fs::read(&act_path).unwrap(), act_before);
        assert_eq!(
            std::fs::metadata(&act_path).unwrap().modified().unwrap(),
            act_mtime_before
        );

        let freshness = override_freshness(&repo);
        let stale = freshness.get("stale_targets").unwrap().as_array().unwrap();
        assert!(stale.iter().any(|target| target.as_str() == Some("act")));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn override_freshness_rejects_fifo_overrides_without_blocking() {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::time::Duration;

        let repo = committed_git_repo("freshness-fifo-override");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        let override_path = repo.join(ONBOARDING_OVERRIDE_PATH);
        std::fs::create_dir_all(override_path.parent().unwrap()).unwrap();
        let fifo_name = std::ffi::CString::new(override_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `fifo_name` is a live NUL-terminated CString, `0o600` is a valid mode, and `mkfifo` reads the path only during this call.
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        // SAFETY: `fifo_name` remains a live NUL-terminated CString; `O_RDONLY | O_NONBLOCK` are valid flags and `open` reads it only during this call.
        let reader_fd =
            unsafe { libc::open(fifo_name.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
        assert!(reader_fd >= 0);
        // SAFETY: `fifo_name` remains a live NUL-terminated CString; `O_WRONLY | O_NONBLOCK` are valid flags and `open` reads it only during this call.
        let writer_fd =
            unsafe { libc::open(fifo_name.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
        assert!(writer_fd >= 0);
        // SAFETY: `reader_fd` is a nonnegative unique descriptor from the successful `open` above and is transferred exactly once to `File`.
        let _fifo_reader = unsafe { std::fs::File::from_raw_fd(reader_fd) };
        // SAFETY: `writer_fd` is a nonnegative unique descriptor from the successful `open` above and is transferred exactly once to `File`.
        let fifo_writer = unsafe { std::fs::File::from_raw_fd(writer_fd) };
        let (started, started_receive) = std::sync::mpsc::channel();
        let (send, receive) = std::sync::mpsc::channel();
        let worker_repo = repo.clone();
        let worker = std::thread::spawn(move || {
            started.send(()).expect("test still waits for worker start");
            let freshness = override_freshness(&worker_repo);
            send.send(freshness)
                .expect("freshness result receiver remains live");
        });
        started_receive
            .recv_timeout(Duration::from_secs(7))
            .expect("finite deadline waits for freshness worker to start");
        let (cancel_watchdog, watchdog_cancelled) = std::sync::mpsc::channel();
        let writer_watchdog = std::thread::spawn(move || {
            // On timeout or caller disconnect, release the FIFO so a
            // regressed reader cannot leave a blocked worker behind.
            let _cancelled_or_timed_out = watchdog_cancelled.recv_timeout(Duration::from_secs(5));
            drop(fifo_writer);
        });
        let freshness = receive
            .recv_timeout(Duration::from_secs(7))
            .expect("finite FIFO watchdog releases any blocked reader");
        let writer_was_released = cancel_watchdog.send(()).is_err();
        worker.join().unwrap();
        writer_watchdog.join().unwrap();
        drop(_fifo_reader);

        assert!(
            !writer_was_released,
            "freshness waited for EOF from the FIFO override"
        );
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(true))
        );
        assert!(freshness
            .get("stale_targets")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|target| target.as_str() == Some("act")));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn override_freshness_rejects_newer_symlink_and_directory_outputs() {
        use std::os::unix::fs::symlink;
        use std::time::{Duration, SystemTime};

        let symlink_repo = committed_git_repo("freshness-symlink-output");
        crate::deploy::deploy_supporting_artifacts(&symlink_repo, false).unwrap();
        let symlink_act = symlink_repo.join(ACT_STARTER_JSON_PATH);
        let expected_act = std::fs::read(&symlink_act).unwrap();
        let now = SystemTime::now();
        let old_output_mtime = now - Duration::from_secs(10);
        let override_mtime = now - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&symlink_act)
            .unwrap()
            .set_modified(old_output_mtime)
            .unwrap();
        let symlink_override = symlink_repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&symlink_override, r#"{"notes": ["A maintainer note"]}"#);
        std::fs::File::options()
            .write(true)
            .open(&symlink_override)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        let target = symlink_repo.join("act-target.json");
        std::fs::write(&target, expected_act).unwrap();
        std::fs::remove_file(&symlink_act).unwrap();
        symlink(Path::new("../../act-target.json"), &symlink_act).unwrap();
        let freshness = override_freshness(&symlink_repo);
        assert!(freshness
            .get("stale_targets")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str() == Some("act")));
        std::fs::remove_dir_all(&symlink_repo).unwrap();

        let directory_repo = committed_git_repo("freshness-directory-output");
        crate::deploy::deploy_supporting_artifacts(&directory_repo, false).unwrap();
        let directory_act = directory_repo.join(ACT_STARTER_JSON_PATH);
        let directory_now = SystemTime::now();
        let old_output_mtime = directory_now - Duration::from_secs(10);
        let override_mtime = directory_now - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&directory_act)
            .unwrap()
            .set_modified(old_output_mtime)
            .unwrap();
        let directory_override = directory_repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&directory_override, r#"{"notes": ["A maintainer note"]}"#);
        std::fs::File::options()
            .write(true)
            .open(&directory_override)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        std::fs::remove_file(&directory_act).unwrap();
        std::fs::create_dir(&directory_act).unwrap();
        let freshness = override_freshness(&directory_repo);
        assert!(freshness
            .get("stale_targets")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str() == Some("act")));
        std::fs::remove_dir_all(&directory_repo).unwrap();
    }

    #[test]
    fn validate_overrides_matches_python_results() {
        let repo = fixture_repo("validate-ovr");
        // Missing file: ok, exists false.
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        assert_eq!(result.get("exists"), Some(&Value::Bool(false)));

        // Invalid JSON → exc.msg without position.
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "not json");
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert_eq!(errors[0].as_str(), Some("invalid JSON: Expecting value"));

        // Non-object root.
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "[1, 2]");
        let result = validate_overrides(&repo);
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert_eq!(
            errors[0].as_str(),
            Some("override root must be a JSON object")
        );

        // Field-level errors; JSON null values are tolerated (Python's
        // `is not None` guard).
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": ["ok", 3], "commands": {}, "summon": [], "extra": null}"#,
        );
        let result = validate_overrides(&repo);
        let errors: Vec<_> = result
            .get("errors")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            errors,
            vec![
                "unknown field $.extra; allowed keys: repo, summon, workspaces, primary_workspace, commands, areas, entrypoints, caution_zones, generated_paths, dangerous_paths, navigation_recipes, notes",
                "notes must be a list of strings",
                "commands must be a list",
                "summon must be an object",
            ]
        );

        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"repo": {"kind": "service", "mystery": true}, "summon": {"other": []}}"#,
        );
        let result = validate_overrides(&repo);
        let errors: Vec<_> = result
            .get("errors")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(errors[0].starts_with("unknown field $.repo.mystery;"));
        assert!(errors[1].starts_with("unknown field $.summon.other;"));

        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": null, "commands": null, "summon": null}"#,
        );
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn invalid_override_marks_telemetry() {
        let repo = fixture_repo("invalid-ovr");
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "not json");
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let telemetry = artifact.get("telemetry").unwrap();
        assert_eq!(telemetry.get("override_invalid"), Some(&Value::Bool(true)));
        assert_eq!(telemetry.get("overrides_applied"), Some(&Value::Bool(true)));
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
