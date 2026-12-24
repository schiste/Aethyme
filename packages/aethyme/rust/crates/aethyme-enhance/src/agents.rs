//! AGENTS.md / CLAUDE.md generation with overrides and legacy-content
//! migration — byte-parity port of the agents-document half of
//! `src/enhance.py`.

use crate::pyjson::{self, Value};
use crate::templates;
use crate::{AGENTS_OVERRIDE_PATH, BLOCK_BEGIN, BLOCK_END};
use sha2::{Digest, Sha256};
use std::path::Path;

mod config;
mod document;
mod guidance;
mod legacy;
mod overrides;
mod receipt;
mod reference;
mod sections;

use config::pr_size_thresholds;
use config::pushes_session_branches;
use config::repository_config;
pub use document::render_agents_document;
#[cfg(test)]
use document::NON_PUSHING_PROTOCOL;
#[cfg(test)]
use document::PUSHING_PROTOCOL;
use guidance::boundary_guidance;
use guidance::file_rule_guidance;
pub use legacy::extract_legacy_agents_content;
pub use legacy::looks_like_generated_agents_document;
pub use overrides::agents_override_template;
pub use overrides::load_agents_overrides;
pub use overrides::validate_agents_overrides;
pub use receipt::generated_policy_receipt;
pub use receipt::is_unedited_generated_policy;
use receipt::normalized_policy_body;
pub use receipt::policy_sha256;
pub use receipt::stamp_generated_policy;
pub(crate) use reference::render_broker_reference;
use reference::render_repo_routing;
use sections::render_agents_override_sections;

pub const GENERATED_POLICY_PREFIX: &str = "<!-- AETHYME-GENERATED:";

const GENERATED_POLICY_SUFFIX: &str = " -->";

pub const COMPACT_POLICY_MAX_BYTES: usize = 12_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedPolicyReceipt {
    pub generator_version: String,
    pub policy_sha256: String,
    pub policy_body: String,
}

/// Upper bound on the generated block, in approximate tokens (bytes / 4),
/// for a broker-configured repository with onboarding and no overrides.
/// Recovery plan P4.5: the root file is read on every turn, so everything
/// beyond what an agent needs before and after an edit lives in the skill's
/// `references/` instead. Override sections are repository-owned and are not
/// counted. Raised from 1,000 for the standing-authorization paragraph
/// (`[authorization]`), which saves the owner a question per session.
pub const GENERATED_POLICY_MAX_TOKENS: usize = 1_200;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hygiene::COMMIT_POLICIES;
    use std::path::PathBuf;

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-agents-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn document_without_repo_uses_the_installed_runtime() {
        let doc = render_agents_document(None).unwrap();
        assert!(doc.contains("aethyme explore"));
        assert!(!doc.contains("AETHYME_ROOT"));
        assert!(!doc.contains("/rust/target/release/aethyme"));
        assert!(doc.ends_with("`dead-code.md`.\n"));
    }

    fn policy_list(types: &[&str]) -> String {
        types
            .iter()
            .map(|commit_type| format!("`{commit_type}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The root file carries the commit policy compressed; the skill's
    /// policy reference carries it in full. Both are held to the typed
    /// policy so neither can drift from what `lint-commit-message` enforces.
    #[test]
    fn generated_commit_guidance_matches_typed_policy() {
        let all: Vec<&str> = COMMIT_POLICIES.iter().map(|p| p.commit_type).collect();
        let substantive: Vec<_> = COMMIT_POLICIES.iter().filter(|p| p.body_required).collect();
        let substantive_types: Vec<&str> = substantive.iter().map(|p| p.commit_type).collect();
        let non_substantive: Vec<&str> = COMMIT_POLICIES
            .iter()
            .filter(|p| !p.body_required)
            .map(|p| p.commit_type)
            .collect();
        let required_sections = substantive
            .first()
            .expect("at least one substantive commit policy")
            .required_sections;
        assert!(substantive
            .iter()
            .all(|policy| policy.required_sections == required_sections));
        assert!(COMMIT_POLICIES
            .iter()
            .filter(|policy| !policy.body_required)
            .all(|policy| policy.required_sections.is_empty()));

        let doc = render_agents_document(None).unwrap();
        assert!(doc.contains(&format!("Types: {}.", policy_list(&all))));
        let sections = required_sections
            .iter()
            .map(|section| format!("`{section}`"))
            .collect::<Vec<_>>();
        let (last, head) = sections.split_last().unwrap();
        assert!(doc.contains(&format!(
            "Substantive commits ({}) need {} and {last} sections; the others may be subject-only.",
            policy_list(&substantive_types),
            head.join(", ")
        )));
        assert!(doc.contains("aethyme repo lint-commit-message"));

        let reference = templates::REF_POLICY_MD;
        assert!(reference.contains(&format!("- Allowed types: {}", policy_list(&all))));
        assert!(reference.contains(&format!(
            "- Substantive commits ({}) must include:",
            policy_list(&substantive_types)
        )));
        for section in required_sections {
            assert!(reference.contains(&format!("  - `{section}`")));
        }
        assert!(reference.contains(&format!(
            "- Non-substantive commits ({}) may use a subject-only message; structured bodies remain optional.",
            policy_list(&non_substantive)
        )));
        assert!(reference.contains(
            "- Section content may start on the header line (`Problem: text`) or the following line (`Problem:` then `text`)."
        ));
    }

    #[test]
    fn both_broker_protocols_allow_read_only_work_without_a_session() {
        for protocol in [PUSHING_PROTOCOL, NON_PUSHING_PROTOCOL] {
            assert!(
                protocol.contains("Read-only work can use an existing checkout without a session")
            );
            assert!(protocol.contains("Start a session before editing."));
            assert!(!protocol.contains("Before running repository tools or audits"));
        }
    }

    #[test]
    fn broker_section_gated_on_config() {
        let repo = fixture_repo("broker");
        let doc = render_agents_document(Some(&repo)).unwrap();
        assert!(!doc.contains("## Broker Coordination: before and after an edit"));
        assert!(!doc.contains("aethyme broker"));
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        std::fs::write(repo.join(".aethyme/gates.toml"), "[[gate]]\n").unwrap();
        let doc = render_agents_document(Some(&repo)).unwrap();
        for needle in [
            "## Broker Coordination: before and after an edit",
            "`aethyme broker status --json`",
            "Add `--session <id>` from another checkout",
            "`aethyme broker status --full --json` without `--session` for repository-wide",
            "`aethyme broker start --task \"<task>\" [--short-name \"<label>\"]`",
            "work only in the worktree it\n   reports",
            "follow the working agreement it prints.",
            "Never edit another\n   session's worktree.",
            "Read-only work can use an existing checkout without a session",
            "Start a session before editing.",
            "before running tools that need dependencies, check its",
            "aethyme broker submit prepare status --session <id> --json",
            "do not assume a fresh worktree has installed dependencies.",
            "Builds, temp files, logs and checkouts go in its `scratch_dir`, never `/tmp`.",
            "`aethyme broker submit --session <id>`",
            "`aethyme broker finish --session <id>`",
            "`aethyme broker commit --session <id> -- <git-commit-args>`",
            "Hook-bypass options and inherited Git routing/config overrides are refused.",
            "`aethyme broker advanced git`",
            "`aethyme broker advanced gh`",
            "editing or submitting never authorizes\npublishing",
            ".aethyme/broker-action-required.md",
            "`references/broker.md`",
        ] {
            assert!(doc.contains(needle), "missing {needle:?}:\n{doc}");
        }
        // The broker section sits before the template's own sections.
        assert!(
            doc.find("## Broker Coordination: before and after an edit")
                < doc.find("## Finding code")
        );
        let tokens = doc.len() / 4;
        assert!(
            tokens <= GENERATED_POLICY_MAX_TOKENS,
            "{tokens} tokens:\n{doc}"
        );
        // What left the root file lives in the reference, in current spellings.
        let reference = render_broker_reference();
        for moved in [
            "aethyme broker status --json  # concise coordination summary (compact)",
            "Routine status gives your worktree's session",
            "without `--session` for repository-wide evidence.",
            "`aethyme broker advanced leases --session <id> --json`",
            "start command is still running",
            "that same command to completion before retrying",
            "session's reported repository",
            "worktree root match the repository you intended",
            "Shared preparation-cache rotation uses a bounded no-follow inventory.",
            "sets exact `bytes_before` to null and",
            "rotates the store. An inventory that reaches its time or entry cap with the",
            "Depth, read, mount, special-node and lease failures still refuse.",
            "aethyme broker status --json",
            "--path <planned-path>",
            "aethyme broker start --adopt --task",
            "Worktrees do not inherit ignored dependencies such as `node_modules/` or",
            "aethyme broker advanced leases claim <path>",
            "aethyme broker advanced exec --session",
            "For preservation archives, check free space on the actual destination",
            "allocation overhead and concurrent writes",
            "If commits need a Git bundle, include its enforced",
            "1 GiB output cap in this known minimum",
            "so the reserve is not guaranteed",
            "A bundle cap refusal keeps the source and leaves the",
            "bounded partial bundle for diagnosis",
            "fully written, verified and synced",
            "Compound filesystem guards should name the failed predicate",
            "AETHYME_TEST_DB_SUFFIX",
            "aethyme broker finish cleanup --all-cleaned --apply",
            "aethyme broker advanced operations reconcile",
            "lands through GitHub: push the session branch",
            "aethyme broker start --reuse --task",
            "aethyme graph materialize --repo .",
            "authority merely to silence a degraded response",
            "local-only",
            "expand gate selection or block submit",
            "do not retry blindly",
        ] {
            assert!(
                reference.contains(moved),
                "broker reference missing {moved:?}"
            );
        }
        std::fs::remove_dir_all(&repo).unwrap();
    }

    fn broker_repo_with_config(tag: &str, config: &str) -> PathBuf {
        let repo = fixture_repo(tag);
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        std::fs::write(repo.join(".aethyme/gates.toml"), "[[gate]]\n").unwrap();
        std::fs::write(repo.join(".aethyme/config.toml"), config).unwrap();
        repo
    }

    #[test]
    fn file_rules_are_stated_by_default_and_follow_the_configured_levels() {
        let default = broker_repo_with_config(
            "file-rules-default",
            "schema = 1\n[delivery]\npush_session_branches = true\n",
        );
        let doc = render_agents_document(Some(&default)).unwrap();
        assert!(
            doc.contains("≤4 functions per code file (ratchet)."),
            "{doc}"
        );
        std::fs::remove_dir_all(&default).unwrap();

        let off = broker_repo_with_config(
            "file-rules-off",
            "schema = 1\n[review.file_rules]\nfunctions_level = \"off\"\nlines_level = \"off\"\n",
        );
        let doc = render_agents_document(Some(&off)).unwrap();
        assert!(!doc.contains("functions per code file"), "{doc}");
        std::fs::remove_dir_all(&off).unwrap();
    }

    #[test]
    fn configured_pr_size_is_stated_and_an_unconfigured_one_is_not() {
        let configured = broker_repo_with_config(
            "pr-size-on",
            "schema = 1\n[delivery]\npush_session_branches = true\n\n[review]\n\
             pr_size = { max_files = 12, max_changed_lines = 300 }\n",
        );
        let doc = render_agents_document(Some(&configured)).unwrap();
        assert!(
            doc.contains("within 12 changed files and 300 \nchanged lines")
                || doc.contains("within 12 changed files and 300 changed lines"),
            "{doc}"
        );
        assert!(doc.contains("`[review] pr_size`"), "{doc}");
        std::fs::remove_dir_all(&configured).unwrap();

        let unconfigured = broker_repo_with_config(
            "pr-size-off",
            "schema = 1\n[delivery]\npush_session_branches = true\n",
        );
        let doc = render_agents_document(Some(&unconfigured)).unwrap();
        assert!(!doc.contains("pr_size"), "{doc}");
        std::fs::remove_dir_all(&unconfigured).unwrap();
    }

    fn rendered_pr_size_guidance(name: &str, level: Option<&str>) -> String {
        let level = level.map_or(String::new(), |level| format!(", level = \"{level}\""));
        let repo = broker_repo_with_config(
            name,
            &format!(
                "schema = 1\n[delivery]\npush_session_branches = true\n\n[review]\n\
                 pr_size = {{ max_files = 12, max_changed_lines = 300{level} }}\n"
            ),
        );
        let doc = render_agents_document(Some(&repo)).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        // Wrapping may split the sentence across lines.
        doc.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn rendered_boundary_guidance(name: &str, table: Option<&str>, pushing: bool) -> String {
        let delivery = if pushing {
            "[delivery]\npush_session_branches = true\n\n"
        } else {
            ""
        };
        let boundaries = table.map_or(String::new(), |table| {
            format!("[review.boundaries]\n{table}\n")
        });
        let repo = broker_repo_with_config(name, &format!("schema = 1\n{delivery}{boundaries}"));
        let doc = render_agents_document(Some(&repo)).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        doc.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    const BOUNDARY_GROUPS: &str =
        "groups = { backend = [\"backend/**\"], frontend = [\"frontend/**\"], docs = [\"docs/**\"] }\n\
         allow = [[\"backend\", \"docs\"]]";

    #[test]
    fn boundary_guidance_follows_the_level_and_is_absent_without_the_table() {
        let error = rendered_boundary_guidance(
            "boundary-lvl-error",
            Some(&format!("level = \"error\"\n{BOUNDARY_GROUPS}")),
            true,
        );
        assert!(
            error.contains("Keep each pull request to one `[review.boundaries]` group (backend, docs, frontend; allowed together: [backend, docs])"),
            "{error}"
        );
        assert!(
            error.contains("refuses a pull request that crosses groups"),
            "{error}"
        );
        assert!(error.contains("Boundary-Exempt: <reason>"), "{error}");

        let warning =
            rendered_boundary_guidance("boundary-lvl-warning", Some(BOUNDARY_GROUPS), true);
        assert!(
            warning.contains("warns after it succeeds when a pull request crosses groups"),
            "{warning}"
        );
        assert!(!warning.contains("refuses a pull request"), "{warning}");

        for (name, level) in [("boundary-lvl-off", "off"), ("boundary-lvl-bogus", "fatal")] {
            let doc = rendered_boundary_guidance(
                name,
                Some(&format!("level = \"{level}\"\n{BOUNDARY_GROUPS}")),
                true,
            );
            assert!(!doc.contains("[review.boundaries]"), "{level}: {doc}");
        }
        let none = rendered_boundary_guidance("boundary-absent", None, true);
        assert!(!none.contains("[review.boundaries]"), "{none}");
        // A repository that does not push session branches never advertises
        // the push refusal.
        let non_pushing = rendered_boundary_guidance(
            "boundary-non-pushing",
            Some(&format!("level = \"error\"\n{BOUNDARY_GROUPS}")),
            false,
        );
        assert!(
            !non_pushing.contains("[review.boundaries]"),
            "{non_pushing}"
        );
    }

    #[test]
    fn pr_size_guidance_has_three_wordings_for_three_levels() {
        let warning = rendered_pr_size_guidance("pr-size-lvl-warning", Some("warning"));
        let omitted = rendered_pr_size_guidance("pr-size-lvl-omitted", None);
        let error = rendered_pr_size_guidance("pr-size-lvl-error", Some("error"));
        let off = rendered_pr_size_guidance("pr-size-lvl-off", Some("off"));

        assert!(warning.contains("warns after it succeeds"), "{warning}");
        assert!(!warning.contains("refuses before publishing"), "{warning}");
        assert_eq!(warning, omitted, "an omitted level is the warning wording");

        assert!(
            error.contains("within 12 changed files and 300 changed lines"),
            "{error}"
        );
        assert!(error.contains("refuses before publishing"), "{error}");
        assert!(!error.contains("warns after it succeeds"), "{error}");

        assert!(
            off.contains(
                "`[review] pr_size` is off (limits are 12 changed files and 300 changed lines)"
            ),
            "{off}"
        );
        assert!(
            off.contains("classifies oversized changes as `large`"),
            "{off}"
        );
        assert!(!off.contains("Keep each pull request within"), "{off}");
        assert!(!off.contains("refuses before publishing"), "{off}");
    }

    #[test]
    fn an_unknown_pr_size_level_states_no_guidance() {
        let doc = rendered_pr_size_guidance("pr-size-lvl-bogus", Some("fatal"));
        assert!(!doc.contains("pr_size"), "{doc}");
    }

    #[test]
    fn automation_issues_policy_is_stated_only_when_allowed() {
        let allowed = broker_repo_with_config(
            "automation-issues-on",
            "schema = 1\n[automation]\nissues = \"allow\"\n",
        );
        let doc = render_agents_document(Some(&allowed)).unwrap();
        assert!(doc.contains("`[automation] issues` policy"), "{doc}");
        assert!(doc.contains("issues upsert --fingerprint <key>"), "{doc}");
        std::fs::remove_dir_all(&allowed).unwrap();
        for (tag, config) in [
            (
                "automation-issues-deny",
                "schema = 1\n[automation]\nissues = \"deny\"\n",
            ),
            ("automation-issues-absent", "schema = 1\n"),
        ] {
            let repo = broker_repo_with_config(tag, config);
            let doc = render_agents_document(Some(&repo)).unwrap();
            assert!(!doc.contains("[automation]"), "{tag}: {doc}");
            std::fs::remove_dir_all(&repo).unwrap();
        }
    }

    /// `[authorization]` grants by default in both delivery variants; an
    /// explicit `false` turns its clause into "ask the owner".
    #[test]
    fn standing_authorizations_are_stated_granted_by_default_and_withheld_when_false() {
        for (tag, config) in [
            (
                "authorization-absent-push",
                "schema = 1\n[delivery]\npush_session_branches = true\n",
            ),
            ("authorization-absent", "schema = 1\n"),
            (
                "authorization-true",
                "schema = 1\n[authorization]\nprepare_session_worktrees = true\n\
                 disposable_test_environments = true\n",
            ),
        ] {
            let repo = broker_repo_with_config(tag, config);
            let doc = render_agents_document(Some(&repo)).unwrap();
            let flat = doc.replace('\n', " ");
            assert!(
                flat.contains(
                    "Standing authorizations (`[authorization]`), for every session without \
                     asking again: `aethyme broker submit prepare --session <id>` in your own \
                     worktree as soon as the broker reports it required (the declared frozen, \
                     pinned installs; no dependency or lockfile change); creating, using and \
                     dropping local test databases and environments named for the session \
                     (`$AETHYME_TEST_DB_SUFFIX` or the script's own scratch name), broker-leased \
                     (`aethyme env`) or made by the repository's declared test or scratch \
                     commands, then dropped (never shared, staging or production data). Nothing \
                     else is implied."
                ),
                "{tag}:\n{doc}"
            );
            assert!(!doc.contains("Ask the owner"), "{tag}:\n{doc}");
            // It follows the protocol, before the template's own sections.
            assert!(
                doc.find("`references/broker.md`") < doc.find("Standing authorizations")
                    && doc.find("Standing authorizations") < doc.find("## Finding code"),
                "{tag}:\n{doc}"
            );
            std::fs::remove_dir_all(&repo).unwrap();
        }

        let withheld = broker_repo_with_config(
            "authorization-false",
            "schema = 1\n[authorization]\nprepare_session_worktrees = false\n\
             disposable_test_environments = false\n",
        );
        let doc = render_agents_document(Some(&withheld)).unwrap();
        assert!(
            doc.replace('\n', " ").contains(
                "Ask the owner before running `aethyme broker submit prepare` or creating test \
                 environments or databases (`[authorization]`)."
            ),
            "{doc}"
        );
        assert!(!doc.contains("Standing authorizations"), "{doc}");
        // Today's preparation wording stays as it was.
        assert!(
            doc.contains("do not assume a fresh worktree has installed dependencies."),
            "{doc}"
        );
        std::fs::remove_dir_all(&withheld).unwrap();

        let mixed = broker_repo_with_config(
            "authorization-mixed",
            "schema = 1\n[authorization]\ndisposable_test_environments = false\n",
        );
        let flat = render_agents_document(Some(&mixed))
            .unwrap()
            .replace('\n', " ");
        assert!(
            flat.contains("asking again: `aethyme broker submit prepare --session <id>`"),
            "{flat}"
        );
        assert!(
            flat.contains("Ask the owner before creating test environments or databases"),
            "{flat}"
        );
        std::fs::remove_dir_all(&mixed).unwrap();
    }

    #[test]
    fn push_policy_turns_the_protocol_into_push_as_you_go() {
        let repo = broker_repo_with_config(
            "push-on",
            "schema = 1\n[delivery]\npush_session_branches = true\n",
        );
        let doc = render_agents_document(Some(&repo)).unwrap();
        for needle in [
            "## Broker Coordination: before and after an edit",
            "`aethyme broker status --json`",
            "Add `--session <id>` from another checkout",
            "`aethyme broker status --full --json` without `--session` for repository-wide",
            "Run `aethyme broker advance --session <id>`",
            "Add `--pr` after the first meaningful",
            "`aethyme broker push --session <id>` directly",
            "Sync before\n   resuming a reused session and validate the current merge candidate",
            "`aethyme broker finish --session <id>`\n   (it refuses while commits are unpushed)",
            "authorizes pushing your own\nsession branch and opening a draft PR; nothing else.",
            "`aethyme broker advanced git`",
            "`references/broker.md`",
        ] {
            assert!(doc.contains(needle), "missing {needle:?}:\n{doc}");
        }
        // The blanket refusal would contradict the policy it now describes.
        assert!(!doc.contains("editing or submitting never authorizes"));
        let tokens = doc.len() / 4;
        assert!(
            tokens <= GENERATED_POLICY_MAX_TOKENS,
            "{tokens} tokens:\n{doc}"
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    /// `broker start` prints the repository's working agreement; the generated
    /// protocol points agents at it in both variants rather than repeating it.
    #[test]
    fn the_protocol_points_agents_at_the_working_agreement() {
        for (tag, config) in [
            (
                "agreement-push",
                "schema = 1\n[delivery]\npush_session_branches = true\n",
            ),
            ("agreement-default", "schema = 1\n"),
        ] {
            let repo = broker_repo_with_config(tag, config);
            let doc = render_agents_document(Some(&repo)).unwrap();
            assert!(
                doc.contains("reports and follow the working agreement it prints."),
                "{tag}: missing the working-agreement pointer:\n{doc}"
            );
            for required in [
                "Installed, trusted hooks deliver current-session actions, relevant peer",
                "`aethyme broker status --json`",
                "`--since-revision <token>` for changes only. Treat deferred checks as unknown.",
                "changes and changes to repository warning counts at prompt and tool boundaries.",
                "`aethyme broker status --full --json` without `--session` for repository-wide",
                "inform: they never block edits or submit. Reconcile before merging and",
                "resolve blockers and refusals.",
            ] {
                assert!(
                    doc.contains(required),
                    "{tag}: missing {required:?}:\n{doc}"
                );
            }
            // The agreement itself lives in `broker start` output only.
            assert!(
                !doc.contains("shared component, helper or pattern"),
                "{tag}:\n{doc}"
            );
            std::fs::remove_dir_all(&repo).unwrap();
        }
    }

    /// Only an explicit `true` grants the push authority; anything else keeps
    /// the default protocol and its pointer to the opt-in.
    #[test]
    fn push_policy_is_granted_only_by_an_explicit_true() {
        for (tag, config) in [
            ("push-off", "[delivery]\npush_session_branches = false\n"),
            (
                "push-string",
                "[delivery]\npush_session_branches = \"true\"\n",
            ),
            ("push-absent", "[delivery]\ndefault = \"pull_request\"\n"),
            ("push-invalid", "[delivery\npush_session_branches = true\n"),
        ] {
            let repo = broker_repo_with_config(tag, config);
            let doc = render_agents_document(Some(&repo)).unwrap();
            assert!(
                doc.contains("editing or submitting never authorizes\npublishing"),
                "{tag}:\n{doc}"
            );
            assert!(
                doc.contains("`[delivery] push_session_branches = true` in `.aethyme/config.toml`"),
                "{tag}: missing opt-in pointer:\n{doc}"
            );
            assert!(!doc.contains("aethyme broker push"), "{tag}:\n{doc}");
            std::fs::remove_dir_all(&repo).unwrap();
        }
    }

    #[test]
    fn broker_reference_documents_the_push_lane_and_its_limits() {
        let reference = render_broker_reference();
        for needle in [
            "Before starting or delegating a fix for shared CI failures or generated",
            "Read the matching task, claimed paths and PR diff even when the graph",
            "Coordinate with the owning session before starting duplicate",
            "an overlap warning does not waive gates.",
            "[delivery] push_session_branches = true",
            "aethyme broker push --session <your-session-id>\n",
            "aethyme broker push --session <your-session-id> --pr",
            "it does not authorize\n   merging, marking a PR ready, or pushing any other ref",
            "--abandon --reason",
            "It\n   promotes nothing; it does not publish a remote branch",
            "`coordination.land-shared-edit-first`",
            "lands through GitHub: push the session branch",
            "`[authorization] prepare_session_worktrees = false`, that preparation is a\n   standing authorization: it covers every session, so do not ask again per\n   session id",
            "with lockfiles unchanged -- no\n   dependency upgrades, additions or lockfile edits.",
            "`[authorization] disposable_test_environments = false`, creating, using and\n   dropping disposable test state is a standing authorization for every\n   session",
            "made by the repository's own declared test or scratch commands",
            "and dropped afterwards. Never a shared,\n   staging or production database",
            "dispatching CI workflows is not covered.",
        ] {
            assert!(reference.contains(needle), "missing {needle:?}");
        }
        for retired in [
            "advanced ship",
            "integration reconcile",
            "main reconcile",
            "promotes to the local integration branch",
        ] {
            assert!(!reference.contains(retired), "still mentions {retired:?}");
        }
    }

    #[test]
    fn both_generated_document_forms_are_recognized() {
        let current = render_agents_document(None).unwrap();
        assert!(looks_like_generated_agents_document(&current));
        let legacy = "# Agent Instructions\nThis repository is **Aethyme-enhanced**\n\
                      ## Quick start (any agent)\n## Detailed reference\n\
                      ## Verifying this enhancement\n";
        assert!(looks_like_generated_agents_document(legacy));
        assert!(!looks_like_generated_agents_document(
            "# Agent Instructions\nmine\n"
        ));
    }

    #[test]
    fn override_sections_reject_unknown_keys() {
        let repo = fixture_repo("overrides");
        std::fs::create_dir_all(repo.join(".aethyme/overrides")).unwrap();
        std::fs::write(
            repo.join(AGENTS_OVERRIDE_PATH),
            r#"{"repo_summary": " Summary here. ", "hard_constraints": ["Never break tenancy", "", 42], "unknown_key": ["ignored"]}"#,
        )
        .unwrap();
        let doc = render_agents_document(Some(&repo)).unwrap();
        assert!(doc.contains("## Aethyme Override Status"));
        let validation = validate_agents_overrides(&repo);
        let errors = validation.get("errors").unwrap().as_array().unwrap();
        assert!(errors.iter().any(|error| {
            error
                .as_str()
                .is_some_and(|error| error.contains("unknown field $.unknown_key"))
        }));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn invalid_override_renders_status_section() {
        let repo = fixture_repo("invalid");
        std::fs::create_dir_all(repo.join(".aethyme/overrides")).unwrap();
        std::fs::write(repo.join(AGENTS_OVERRIDE_PATH), "{broken").unwrap();
        let doc = render_agents_document(Some(&repo)).unwrap();
        assert!(doc.contains("## Aethyme Override Status"));
        assert!(doc.contains("is invalid JSON"));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn agents_override_template_matches_python_dumps_shape() {
        let json = pyjson::dumps_indent2(&agents_override_template());
        assert!(json.starts_with(
            "{\n  \"repo_summary\": \"One-paragraph repo-specific summary for agents.\","
        ));
        assert!(json.contains("\"maintainer_markdown\": \"## Domain Notes\\n\\nAdd compact repo-specific guidance here.\""));
    }

    #[test]
    fn validate_agents_overrides_matches_python_results() {
        let repo = fixture_repo("validate");
        let result = validate_agents_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        assert_eq!(result.get("exists"), Some(&Value::Bool(false)));

        std::fs::create_dir_all(repo.join(".aethyme/overrides")).unwrap();
        std::fs::write(repo.join(AGENTS_OVERRIDE_PATH), "{broken").unwrap();
        let result = validate_agents_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(false)));

        // Null repo_summary/maintainer_markdown error (key present, not a
        // string); null list keys are tolerated (`is not None` guard).
        std::fs::write(
            repo.join(AGENTS_OVERRIDE_PATH),
            r#"{"repo_summary": null, "hard_constraints": null, "validation_rules": ["ok", 5], "maintainer_markdown": 3}"#,
        )
        .unwrap();
        let result = validate_agents_overrides(&repo);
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
                "repo_summary must be a string",
                "validation_rules must be a list of strings",
                "maintainer_markdown must be a string",
            ]
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn legacy_content_extraction_matches_python() {
        // Block-managed file: keep surroundings.
        let existing = format!("intro\n\n{BLOCK_BEGIN}\ngen\n{BLOCK_END}\n\noutro\n");
        assert_eq!(
            extract_legacy_agents_content(&existing).unwrap(),
            "intro\n\noutro"
        );
        // Generated document: nothing to migrate.
        let generated = render_agents_document(None).unwrap();
        assert_eq!(extract_legacy_agents_content(&generated).unwrap(), "");
        // Hand-written content: migrated verbatim (stripped).
        assert_eq!(
            extract_legacy_agents_content("  my notes\n").unwrap(),
            "my notes"
        );
    }
}
