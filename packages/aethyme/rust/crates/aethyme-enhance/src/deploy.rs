//! The `enhance deploy` / `enhance verify` pipeline — byte-parity port
//! of `src/enhance.py`'s deploy(), verify(), summarize(), settings
//! merge, hook deployment, and legacy-content migration.

use crate::agents::{
    extract_legacy_agents_content, generated_policy_receipt, load_agents_overrides,
    looks_like_generated_agents_document, policy_sha256, render_agents_document,
    render_broker_reference,
};
use crate::artifact::ensure_no_symlink_in_path;
pub use crate::artifact::{DeployAction, TARGETS};
use crate::onboarding::{
    expected_onboarding_files, override_freshness, recommendation_summary, ACT_STARTER_JSON_PATH,
    ONBOARDING_JSON_PATH,
};
use crate::pyjson::{self, Value};
use crate::telemetry::{
    act_summary_payload, append_event, event_payload_from_generated_artifacts,
    onboarding_summary_payload, summarize_events, write_status_artifacts,
};
use crate::{AGENTS_OVERRIDE_PATH, PLACEHOLDER};
use std::path::Path;

mod agents_document;
mod file_modes;
mod generated;
mod hooks;
mod install;
mod settings;
mod text;
mod verdict;
mod verify;

use agents_document::drop_stale_generated_agents_override;
use agents_document::ensure_agents_document;
use agents_document::migrate_legacy_agents_content;
use file_modes::create_parent_dirs;
use file_modes::ensure_executable;
pub(crate) use file_modes::is_executable;
pub use generated::generated_artifact_contents;
pub use generated::is_generated_artifact_path;
pub use generated::may_hold_generated_artifacts;
use hooks::add_session_start_hook;
pub(crate) use hooks::settings_has_hook;
pub use install::deploy;
pub use install::deploy_supporting_artifacts;
pub(crate) use settings::ensure_settings_hook;
use settings::generated_settings_text;
use text::read_text;
use text::render_target;
use text::write_text;
pub use verdict::is_ok;
pub use verdict::summarize;
use verify::policy_receipt_body_is_intact;
pub use verify::verify;
#[cfg(test)]
use verify::verify_policy_content;

/// Settings file that gets MERGED rather than templated.
pub const SETTINGS_FILE: &str = ".claude/settings.local.json";

const HOOK_COMMAND: &str = ".claude/hooks/aethyme-load-context.sh";

#[derive(Debug, Clone)]
pub struct VerifyResult {
    pub relative_path: String,
    /// Portable repository policy fails verification when absent. Optional
    /// local integrations are reported without making a clean clone invalid.
    pub required: bool,
    pub exists: bool,
    pub placeholder_present: bool,
    pub matches_canonical: bool,
    pub policy_provenance: Option<PolicyProvenance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyProvenance {
    Current,
    StaleGenerated { generator_version: String },
    ModifiedAfterGeneration { generator_version: String },
    LegacyGenerated,
    Unmanaged,
}

/// Interpret the public verification record once for both the exit code
/// and the CLI marker. Optional integrations never fail a deployment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Verdict {
    Ok,
    Warn,
    Fail,
}

/// Refresh repo-local experience status artifacts.
pub fn refresh_status(repo: &Path) -> Result<Value, String> {
    write_status_artifacts(repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_detection_requires_the_session_start_entry() {
        let unrelated =
            pyjson::loads(r#"{"note":".claude/hooks/aethyme-load-context.sh"}"#).unwrap();
        assert!(!settings_has_hook(&unrelated));
        let mut settings = Value::object();
        assert!(add_session_start_hook(&mut settings));
        assert!(settings_has_hook(&settings));
        assert!(is_executable(".codex/skills/aethyme/aethyme-explore"));
        assert!(!is_executable("notes-about-aethyme-explore"));
    }

    #[test]
    fn verdicts_cover_all_verification_flag_combinations() {
        for mask in 0..32 {
            let strict = mask & 1 != 0;
            let record = VerifyResult {
                relative_path: if strict { "AGENTS.md" } else { "skill.md" }.into(),
                required: mask & 2 != 0,
                exists: mask & 4 != 0,
                placeholder_present: mask & 8 != 0,
                matches_canonical: mask & 16 != 0,
                policy_provenance: None,
            };
            let invalid = !record.exists
                || record.placeholder_present
                || (strict && !record.matches_canonical);
            let expected = if !invalid {
                Verdict::Ok
            } else if record.required {
                Verdict::Fail
            } else {
                Verdict::Warn
            };
            assert_eq!(record.verdict(), expected, "mask {mask}");
            assert_eq!(is_ok(&[record]), expected != Verdict::Fail);
        }
    }
    use std::path::PathBuf;

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-deploy-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "# Fixture\n").unwrap();
        dir
    }

    #[test]
    fn generated_artifact_catalog_matches_what_deploy_writes() {
        let repo = fixture_repo("generated-catalog");
        let actions = deploy(&repo, true).unwrap();
        let mut proven = 0;
        for action in &actions {
            let candidates = generated_artifact_contents(&action.relative_path);
            if candidates.is_empty() {
                continue;
            }
            let written = std::fs::read_to_string(repo.join(&action.relative_path)).unwrap();
            assert!(
                candidates.contains(&written),
                "{} is not catalogued byte for byte",
                action.relative_path
            );
            proven += 1;
        }
        // Every target except CLAUDE.md, plus the fresh settings file.
        assert_eq!(proven, TARGETS.len());
        for (path, _) in TARGETS {
            assert_eq!(
                generated_artifact_contents(path).is_empty(),
                *path == "CLAUDE.md",
                "{path}"
            );
        }
        assert!(generated_artifact_contents("CLAUDE.md").is_empty());
        assert!(generated_artifact_contents(".claude/settings.local.json.bak").is_empty());
        assert!(may_hold_generated_artifacts(".claude/hooks"));
        assert!(may_hold_generated_artifacts(".claude"));
        assert!(may_hold_generated_artifacts(
            ".codex/skills/aethyme/references/"
        ));
        assert!(!may_hold_generated_artifacts(
            ".claude/hooks/aethyme-load-context.sh"
        ));
        assert!(!may_hold_generated_artifacts(".claude/hook"));
        assert!(!may_hold_generated_artifacts("target"));
        assert!(!may_hold_generated_artifacts(""));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn merged_or_edited_settings_are_not_generated_artifacts() {
        let repo = fixture_repo("generated-settings-merge");
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(
            repo.join(SETTINGS_FILE),
            "{\"permissions\": {\"allow\": [\"Bash(ls:*)\"]}}\n",
        )
        .unwrap();
        ensure_settings_hook(&repo).unwrap();
        let merged = std::fs::read_to_string(repo.join(SETTINGS_FILE)).unwrap();
        assert!(!generated_artifact_contents(SETTINGS_FILE).contains(&merged));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn deploy_writes_all_targets_and_settings() {
        let repo = fixture_repo("full");
        let actions = deploy(&repo, true).unwrap();
        // AGENTS.md is inserted first; settings merge is last.
        assert_eq!(actions.first().unwrap().relative_path, "AGENTS.md");
        assert_eq!(actions.last().unwrap().relative_path, SETTINGS_FILE);
        for action in &actions {
            let expected = if action.relative_path == "README.md" {
                "updated"
            } else {
                "created"
            };
            assert_eq!(action.action, expected, "{}", action.relative_path);
        }
        // 1 AGENTS + README + 6 onboarding + 22 targets + settings = 31.
        assert_eq!(actions.len(), 31);

        let codex_broker_reference =
            std::fs::read_to_string(repo.join(".codex/skills/aethyme/references/broker.md"))
                .unwrap();
        let claude_broker_reference =
            std::fs::read_to_string(repo.join(".claude/skills/aethyme/references/broker.md"))
                .unwrap();
        assert_eq!(codex_broker_reference, claude_broker_reference);
        for required in [
            "lands through GitHub: push the session branch",
            "aethyme broker push --session <your-session-id> --pr",
            "Never write to `/tmp`\n   by name",
        ] {
            assert!(
                codex_broker_reference.contains(required),
                "generated broker reference is missing {required:?}"
            );
        }
        assert!(!codex_broker_reference.contains("main reconcile"));

        let settings = std::fs::read_to_string(repo.join(SETTINGS_FILE)).unwrap();
        assert_eq!(
            settings,
            "{\n  \"hooks\": {\n    \"SessionStart\": [\n      {\n        \"matcher\": \"\",\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \".claude/hooks/aethyme-load-context.sh\"\n          }\n        ]\n      }\n    ]\n  }\n}\n"
        );

        // The hook and both Explore wrappers are executable.
        use std::os::unix::fs::PermissionsExt;
        for executable in [
            ".claude/hooks/aethyme-load-context.sh",
            ".claude/skills/aethyme/aethyme-explore",
            ".codex/skills/aethyme/aethyme-explore",
        ] {
            let mode = std::fs::metadata(repo.join(executable))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "{executable} is not executable");
        }

        let readme = std::fs::read_to_string(repo.join("README.md")).unwrap();
        assert!(readme.starts_with("# Fixture\n"));
        assert!(readme.contains("<!-- AETHYME:BEGIN skill-learning -->"));

        // Content-addressed onboarding excludes its own generated outputs,
        // so an unchanged source snapshot makes the whole deploy idempotent.
        let actions = deploy(&repo, false).unwrap();
        let changed: Vec<&str> = actions
            .iter()
            .filter(|a| a.action != "unchanged")
            .map(|a| a.relative_path.as_str())
            .collect();
        assert!(
            changed.is_empty(),
            "unexpected changed targets: {changed:?}"
        );

        let results = verify(&repo).unwrap();
        assert!(is_ok(&results));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn generated_agents_and_claude_share_the_advisory_lifecycle_contract() {
        let repo = fixture_repo("broker-advisory-protocol");
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        std::fs::write(repo.join(".aethyme/gates.toml"), "[[gate]]\n").unwrap();

        deploy(&repo, true).unwrap();

        let agents = std::fs::read_to_string(repo.join("AGENTS.md")).unwrap();
        let claude = std::fs::read_to_string(repo.join("CLAUDE.md")).unwrap();
        assert_eq!(agents, claude);
        // The root file stays compact (recovery plan P4.5) and points at the
        // reference, which carries the advisory lifecycle in full.
        assert!(
            agents.contains("`references/broker.md`"),
            "root guidance must point at the broker reference"
        );
        let reference =
            std::fs::read_to_string(repo.join(".codex/skills/aethyme/references/broker.md"))
                .unwrap();
        for required in [
            "Treat broker advisories as delivered work context",
            "aethyme broker status --json",
            "gitignored persistence projection",
            "Acknowledging a notice stops repeat delivery",
            "expand gate selection or block submit",
        ] {
            assert!(
                reference.contains(required),
                "missing reference clause: {required}"
            );
        }

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn supporting_artifact_deploy_never_touches_root_policy() {
        let repo = fixture_repo("supporting-only");
        std::fs::write(repo.join("AGENTS.md"), "maintainer agents policy\n").unwrap();
        std::fs::write(repo.join("CLAUDE.md"), "maintainer claude policy\n").unwrap();

        let readme_before = std::fs::read(repo.join("README.md")).unwrap();
        let actions = deploy_supporting_artifacts(&repo, true).unwrap();
        assert_eq!(
            std::fs::read(repo.join("README.md")).unwrap(),
            readme_before
        );

        assert_eq!(
            std::fs::read_to_string(repo.join("AGENTS.md")).unwrap(),
            "maintainer agents policy\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("CLAUDE.md")).unwrap(),
            "maintainer claude policy\n"
        );
        assert!(actions
            .iter()
            .all(|action| { !matches!(action.relative_path.as_str(), "AGENTS.md" | "CLAUDE.md") }));
        assert!(!repo
            .join(".aethyme/generated/experience-telemetry.jsonl")
            .exists());
    }

    #[test]
    fn settings_merge_preserves_user_content() {
        let repo = fixture_repo("settings-merge");
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(
            repo.join(SETTINGS_FILE),
            "{\"permissions\": {\"allow\": [\"Bash(ls:*)\"]}, \"hooks\": {\"PostToolUse\": []}}\n",
        )
        .unwrap();
        let action = ensure_settings_hook(&repo).unwrap();
        assert_eq!(action.action, "updated");
        let merged = std::fs::read_to_string(repo.join(SETTINGS_FILE)).unwrap();
        // User keys keep their positions; SessionStart appends inside hooks.
        assert!(merged.starts_with("{\n  \"permissions\": {"));
        assert!(merged.contains("\"PostToolUse\": [],"));
        assert!(merged.contains("\"SessionStart\": ["));
        // Idempotent.
        let action = ensure_settings_hook(&repo).unwrap();
        assert_eq!(action.action, "unchanged");
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn non_object_settings_backed_up() {
        let repo = fixture_repo("settings-bak");
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(repo.join(SETTINGS_FILE), "[1, 2]\n").unwrap();
        let action = ensure_settings_hook(&repo).unwrap();
        assert_eq!(action.action, "created");
        assert!(repo.join(".claude/settings.local.json.bak").exists());
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn legacy_agents_content_migrates_to_overrides() {
        let repo = fixture_repo("legacy");
        std::fs::write(repo.join("AGENTS.md"), "Hand-written policy.\n").unwrap();
        let actions = deploy(&repo, false).unwrap();
        // Migration action reported, override created.
        assert!(actions
            .iter()
            .any(|a| a.relative_path == AGENTS_OVERRIDE_PATH && a.action == "created"));
        let override_text = std::fs::read_to_string(repo.join(AGENTS_OVERRIDE_PATH)).unwrap();
        assert_eq!(
            override_text,
            "{\n  \"maintainer_markdown\": \"Hand-written policy.\"\n}\n"
        );
        // The regenerated AGENTS.md carries the migrated note.
        let agents = std::fs::read_to_string(repo.join("AGENTS.md")).unwrap();
        assert!(agents.contains("## Maintainer Notes\n\nHand-written policy."));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn stale_generated_override_is_dropped() {
        let repo = fixture_repo("stale");
        std::fs::create_dir_all(repo.join(".aethyme/overrides")).unwrap();
        // A maintainer_markdown that IS the generated document.
        let generated = render_agents_document(None).unwrap();
        let mut overrides = Value::object();
        overrides.set("maintainer_markdown", Value::str(generated));
        std::fs::write(
            repo.join(AGENTS_OVERRIDE_PATH),
            format!("{}\n", pyjson::dumps_indent2(&overrides)),
        )
        .unwrap();
        let action = drop_stale_generated_agents_override(&repo)
            .unwrap()
            .unwrap();
        assert_eq!(action.action, "updated");
        // Nothing else in the override file → deleted outright.
        assert!(!repo.join(AGENTS_OVERRIDE_PATH).exists());
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn policy_provenance_distinguishes_stale_generation_from_later_edits() {
        let canonical = render_agents_document(None).unwrap();
        let prior_body =
            "This file is generated by Aethyme. Do not edit it directly.\n\nPrior policy.\n";
        let prior = crate::agents::stamp_generated_policy(prior_body, "0.3.0");

        let (matches, provenance) = verify_policy_content(&prior, &canonical);
        assert!(!matches);
        assert_eq!(
            provenance,
            PolicyProvenance::StaleGenerated {
                generator_version: "0.3.0".into()
            }
        );

        let edited = format!("{prior}\nManual direct edit.\n");
        let (matches, provenance) = verify_policy_content(&edited, &canonical);
        assert!(!matches);
        assert_eq!(
            provenance,
            PolicyProvenance::ModifiedAfterGeneration {
                generator_version: "0.3.0".into()
            }
        );
    }

    #[test]
    fn inert_local_bridge_verifies_and_survives_generated_redeploy() {
        let repo = fixture_repo("local-bridge");
        deploy(&repo, true).unwrap();
        crate::local::install_bridge(&repo).unwrap();

        let mut results = verify(&repo).unwrap();
        for relative in ["AGENTS.md", "CLAUDE.md"] {
            let result = results
                .iter()
                .find(|result| result.relative_path == relative)
                .unwrap();
            assert!(
                result.matches_canonical,
                "{relative} should verify after installing the bridge: {:?}",
                result.policy_provenance
            );
            assert!(std::fs::read_to_string(repo.join(relative))
                .unwrap()
                .contains(crate::local::BRIDGE_BLOCK));
        }

        deploy(&repo, false).unwrap();
        results = verify(&repo).unwrap();
        for relative in ["AGENTS.md", "CLAUDE.md"] {
            let result = results
                .iter()
                .find(|result| result.relative_path == relative)
                .unwrap();
            assert!(result.matches_canonical, "{relative} should remain valid");
            assert!(
                std::fs::read_to_string(repo.join(relative))
                    .unwrap()
                    .contains(crate::local::BRIDGE_BLOCK),
                "redeployment must preserve the local bridge in {relative}"
            );
        }

        let agents_path = repo.join("AGENTS.md");
        let agents = std::fs::read_to_string(&agents_path)
            .unwrap()
            .replace("do not run Aethyme", "probe for Aethyme");
        std::fs::write(&agents_path, agents).unwrap();
        let error = deploy(&repo, false).unwrap_err();
        assert!(error.contains("customized generated policy AGENTS.md"));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn deploy_refuses_modified_generated_policy_before_writing() {
        let repo = fixture_repo("customized-policy");
        deploy(&repo, true).unwrap();
        let before_skill = std::fs::read(repo.join(".codex/skills/aethyme/SKILL.md")).unwrap();
        let mut agents = std::fs::read_to_string(repo.join("AGENTS.md")).unwrap();
        agents.push_str("\nmaintainer direct edit\n");
        std::fs::write(repo.join("AGENTS.md"), agents).unwrap();

        let error = deploy(&repo, true).unwrap_err();
        assert!(error.contains("customized generated policy AGENTS.md"));
        assert!(error.contains("broker status readiness plan --repo . --diff"));
        assert_eq!(
            std::fs::read(repo.join(".codex/skills/aethyme/SKILL.md")).unwrap(),
            before_skill
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    fn outside_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-outside-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, u32)> {
        use std::os::unix::fs::PermissionsExt;
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                let bytes = std::fs::read(&path).unwrap_or_default();
                (path, bytes, mode)
            })
            .collect();
        entries.sort();
        entries
    }

    #[test]
    fn deploy_refuses_symlinked_target_file() {
        use std::os::unix::fs::PermissionsExt;
        let repo = fixture_repo("symlink-file");
        let outside = outside_dir("symlink-file");
        let victim = outside.join("victim");
        std::fs::write(&victim, "outside content\n").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::create_dir_all(repo.join(".claude/hooks")).unwrap();
        let link = repo.join(".claude/hooks/aethyme-load-context.sh");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let before = snapshot(&outside);

        let error = deploy(&repo, true).unwrap_err();
        assert!(
            error.contains("refusing to write through symlink"),
            "{error}"
        );
        assert!(error.contains("aethyme-load-context.sh"), "{error}");
        assert_eq!(
            snapshot(&outside),
            before,
            "no bytes or modes change outside"
        );
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "outside content\n"
        );
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn deploy_refuses_symlinked_parent_directory() {
        let repo = fixture_repo("symlink-parent");
        let outside = outside_dir("symlink-parent");
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join(".claude/skills")).unwrap();

        let error = deploy(&repo, true).unwrap_err();
        assert!(
            error.contains("refusing to write through symlink"),
            "{error}"
        );
        assert!(error.contains(".claude/skills"), "{error}");
        assert!(
            snapshot(&outside).is_empty(),
            "nothing may be written through the linked directory"
        );
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn deploy_through_a_linked_repo_root_still_works() {
        let repo = fixture_repo("linked-root");
        let alias = std::env::temp_dir().join(format!(
            "aethyme-enhance-deploy-linked-root-alias-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&alias);
        std::os::unix::fs::symlink(&repo, &alias).unwrap();
        deploy(&alias, true).unwrap();
        assert!(repo.join(".claude/skills/aethyme/SKILL.md").is_file());
        let _ = std::fs::remove_file(&alias);
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
