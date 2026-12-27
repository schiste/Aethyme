//! Certification and scaffolding — two deliberately separate concerns
//! (decision 2026-07-13: certification covers ONLY highly deterministic
//! topics; anything that adapts to the repo sits elsewhere).
//!
//! **`certify()`** — the certification method. Strictly read-only, no
//! judgment, no generation: verifies facts (git version, repo, HEAD,
//! binary shadowing, config presence + validity, gitignore contract,
//! protocol presence, db integrity). Same repository state → same
//! report, with a scriptable exit code. This is the recurring
//! inspection; it never writes a byte.
//!
//! **`scaffold()`** — deterministic writes only: the artifacts the
//! broker itself needs, whose bytes are ALWAYS identical regardless of
//! the repo (config.toml skeleton, .gitignore block, broker database
//! with its fixed schema), plus a managed README guidance section. Existing
//! user content is preserved; a second run changes
//! nothing. Certify and scaffold are the "always exactly the same"
//! pair — one reads, one writes.
//!
//! **`draft_gates()`** — adaptive, deliberately separate (`aethyme
//! broker gates draft`): sniffs the repo's manifests and drafts a
//! gates.toml. Its output depends on the repo, which is exactly why it
//! is neither certification nor scaffolding.
//!
//! **`draft_prepare()`** — adaptive, same reasoning: drafts a
//! prepare.toml, and only for ecosystems whose install command
//! deterministically creates the outputs it declares.
//!
//! Shared rules: no network, no clocks; generated files contain no
//! timestamps and no absolute paths; report ordering is fixed.

use crate::broker::{Broker, BrokerOpError};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod accessors;
mod binary_checks;
mod certify;
mod config_checks;
mod enrollment;
mod facts;
mod files;
mod gate_draft;
mod gates_check;
mod gitignore;
mod guided;
mod managed_block;
mod manifests;
mod node_steps;
mod prepare_draft;
mod prepare_file;
mod programs;
mod protocol;
mod scaffold;

use binary_checks::check_binary_shadowing;
use binary_checks::check_binary_version;
use binary_checks::check_git_output;
use binary_checks::check_git_version;
pub use certify::certify;
use certify::check_graph_enrollment;
use certify::check_retention_policy;
use config_checks::check_config_valid;
#[cfg(test)]
use config_checks::unknown_config_keys;
use enrollment::check_enrollment_visibility;
use enrollment::check_gitignore_contract;
use enrollment::read_gitignore;
pub use facts::certification_facts;
use facts::retention_certification_check;
use files::ensure_file;
use files::publish_new;
pub use gate_draft::draft_gate_config;
use gates_check::validate_gates;
use gitignore::ensure_gitignore_block;
pub use guided::guided_init;
use managed_block::gitignore_contract_satisfied;
use managed_block::has_unterminated_managed_gitignore_block;
use managed_block::replace_managed_gitignore_block;
use manifests::detects_any_manifest;
use manifests::makefile_has_test_target;
use manifests::manifest_exists;
use node_steps::node_runner;
use node_steps::node_script_command;
use node_steps::node_step;
use node_steps::package_json_scripts;
pub use prepare_draft::draft_prepare_config;
pub use prepare_draft::prepare_guidance;
pub use prepare_file::draft_prepare;
use programs::which_aethyme;
use protocol::protocol_detail;
use protocol::protocol_status;
pub use scaffold::draft_gates;
pub use scaffold::scaffold;
pub use scaffold::scaffold_local;

const PYTEST_SAFE_COMMAND: &str = "python3 -c \"import os, sys; sys.path = [p for p in sys.path if p not in ('', os.getcwd())]; import pytest; raise SystemExit(pytest.console_main())\" -q";

pub const ACTIVATION_MARKER_RELPATH: &str = "aethyme-broker/enrollment.json";

pub const ACTIVATION_MARKER_CONTENT: &str =
    "{\"schema_version\":1,\"coordination\":\"required\"}\n";

/// Machine-readable outcome of one certification check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// Requirement met (or, in write mode, already in place).
    Pass,
    /// Written by this run (write mode only).
    Created,
    /// Advisory problem — certification proceeds.
    Warn,
    /// Requirement not met — certification fails.
    Fail,
    /// Phase not yet available in the Rust pipeline.
    Skipped,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Check {
    /// Stable identifier, e.g. `certify.git-version`.
    pub id: &'static str,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, serde::Serialize)]
pub struct InitReport {
    pub check_mode: bool,
    pub checks: Vec<Check>,
}

/// Repository identity discovered while collecting certification facts.
///
/// Paths remain process-local inputs and are intentionally not serialized in
/// the stable certification or readiness contracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificationRepository {
    checkout_root: PathBuf,
    main_root: PathBuf,
    source_head: Option<String>,
}

/// Typed, deterministic inputs shared by certification and readiness.
///
/// Collection performs repository-local reads only. Broker storage is kept
/// out of this layer because opening legacy storage can migrate it; callers
/// that need operational facts must use an explicitly non-mutating snapshot.
#[derive(Debug, Clone)]
pub struct CertificationFacts {
    pub checks: Vec<Check>,
    pub repository: Option<CertificationRepository>,
}

/// Machine-readable outcome of one guided `aethyme init` run: the three
/// phases in execution order. `None` phases did not run — see each
/// field's doc for the (single) reason why.
#[derive(Debug, serde::Serialize)]
pub struct GuidedInitReport {
    /// Phase 1 — read-only certification (always runs).
    pub certify: InitReport,
    /// Phase 2 — deterministic scaffolding. `None` when certification
    /// failed: init stops before writing anything.
    pub scaffold: Option<InitReport>,
    /// Phase 3 — adaptive gate drafting. `None` when it was skipped
    /// because `.aethyme/gates.toml` already existed (never overwritten)
    /// or because certification failed.
    pub gates: Option<InitReport>,
    /// Phase 4 — adaptive preparation drafting. `None` when it was skipped
    /// because `.aethyme/prepare.toml` already existed (never overwritten)
    /// or because certification failed.
    ///
    /// Added because readiness tells a customer to "declare reproducible
    /// dependency preparation" and the only command it named was
    /// `prepare status`, which is read-only and can never create the file.
    /// The diagnosis was correct and its remediation impossible to follow.
    pub prepare: Option<InitReport>,
    /// True when this run wrote anything at all; a second invocation on
    /// the same repository must report `false`.
    pub changed: bool,
    /// One post-run, read-only readiness snapshot. This is captured after
    /// every phase that was allowed to run and is the authority for both
    /// text and JSON setup outcomes.
    pub readiness: crate::ReadinessReport,
}

/// Current config.toml schema. The top-level `schema` key is optional;
/// absent means "schema 1".
pub const CONFIG_SCHEMA_VERSION: i64 = 1;

// ── certify helpers ──────────────────────────────────────────────────

// ── regulate helpers ─────────────────────────────────────────────────

const UNTERMINATED_MANAGED_BLOCK_DETAIL: &str = ".gitignore has `# aethyme-broker:begin` without a following \
     `# aethyme-broker:end`; add the end marker after the managed entries \
     (or delete the begin marker), then rerun";

const CONFIG_TEMPLATE: &str = "\
# Aethyme broker configuration (generated by `aethyme init`; edit freely).
#
# Known sections/keys (schema 1):
#   schema            optional; the config schema version (currently 1)
#   [promote] mode    \"auto\" | \"manual\" | \"verify-only\"
#   [promote] branch  integration branch name
#   [delivery] push_session_branches  true | false (default false; authorizes `broker push`)
#   [merge_acceptance] required_gates / required_reviews  lists of required evidence (default empty)
#   [authorization] prepare_session_worktrees  true | false (default true; standing `submit prepare`)
#   [authorization] disposable_test_environments  true | false (default true; session test databases)
#   [issue_workflows] issue_sets  \"allow\" | \"deny\" (default deny)
#   [broker.pr] open_as  \"draft\" | \"ready\" (default draft for new PRs)
#   [leases]  ignore  paths never leased (trailing / = directory prefix)
#   [leases.routing] category = [\"path/\", \"exact/file\"]
#   [worktrees] root  absolute directory for session worktrees (default: per-user host state)
#   [worktrees] min_free_bytes  free space the root must keep (default: gate headroom)
#   [worktrees] max_checkouts  maximum linked checkouts (default 32; 0 disables)
#   [worktrees] sparse_paths  optional tracked directories for new session checkouts
#   [worktree_freshness] max_age_seconds  prior-observation stale threshold (default 900)
#     An age at or above the threshold is stale; zero marks all prior observations stale.
#   [command_temp] enabled  per-command TMPDIR inside the session scratch (default true)
#   [session] guidance  working agreement `broker start` shows (default built in; [] disables)
# Unknown keys are generally ignored; typed policy sections refuse invalid
# values before acting. Certify warns on unknown keys.

schema = 1

[promote]
# Submit verifies and promotes nothing: the repository ships through pull
# requests. \"verify-only\" is the only mode; local promotion was removed, and an
# old \"auto\" or \"manual\" value is ignored with a status warning to delete it.
mode = \"verify-only\"
# branch = \"aethyme/integration\"

# [delivery]
# `push_session_branches = true` authorizes agents to push their own session
# branch (`aethyme broker push`) and open a pull request
# (`aethyme broker push --pr`) while they work, so no work exists only in a
# worktree. It authorizes nothing else: no merging and no other refs. For a
# repository that delivers through pull requests.
# push_session_branches = true

# [authorization]
# Standing authorizations for every session, both on when absent. The first
# lets agents run `aethyme broker submit prepare --session <id>` (the declared,
# pinned installs; no lockfile edits) without asking; the second lets them
# create, use and drop local test databases and environments named for the
# session and dropped afterwards (never shared, staging or production). Set a
# key to false to make agents ask the owner first.
# prepare_session_worktrees = true
# disposable_test_environments = true

# How broker push --pr opens a new pull request. Read from the trusted default
# branch; changing it never edits an existing pull request.
# [broker.pr]
# open_as = \"draft\" # default; use \"ready\" to open new PRs ready for review
# watch_on_start = false # opt-in: associate a watch when push --pr confirms the PR

# Where session worktrees are created. The default is the per-user host-state
# directory. A root set here supersedes it only while it already exists (it is
# never created, so an unplugged drive is never replaced by an empty
# directory), is outside the repository and has min_free_bytes free; otherwise
# `broker start` uses the default and says why. The key is committed, so a
# machine without this path keeps the default.
# [worktrees]
# root = \"/Volumes/External/aethyme-worktrees\"
# min_free_bytes = 8589934592

# The working agreement `broker start` prints for every new or reused session:
# at most 6 single-line entries of up to 240 characters. Leave it absent for
# the built-in default (shown below; its first line mentions `broker push` only
# when push_session_branches is enabled), or set `guidance = []` to show none.
# [session]
# guidance = [
#   \"Commit one small, coherent step at a time: stage explicit paths only (never `git add -A` or `git add .`), check `git diff --cached` before each commit, then `aethyme broker push`; open a draft PR after the first meaningful commit.\",
#   \"Keep each PR to one concern that a reviewer can read in one sitting; split unrelated changes into separate sessions.\",
#   \"Before writing new code, look for an existing shared component, helper or pattern, and reuse or extend it (`aethyme explore --request \\\"where is …\\\"`). Don't add a parallel path, and don't leave duplicated logic behind.\",
#   \"Keep each function and module focused on one responsibility, behind a narrow interface; prefer the simple, direct version over a speculative abstraction.\",
#   \"Every behaviour change ships with a test that fails without it.\",
#   \"Before finishing: nothing unintended committed or pushed, tree clean, branch pushed, PR up to date, and the remaining risks stated in the PR.\",
# ]

# [leases]
# ignore = [\"generated/\"]   # entries ending in / are directory prefixes
#
# [leases.routing]
# backend = [\"backend/\", \"db/schema.sql\"]
# frontend = [\"frontend/\"]
";

/// Deterministic `.aethyme/prepare.toml` draft from the same manifest
/// sniffing that drafts gates.
///
/// A step is emitted only where the ecosystem's install command
/// deterministically creates every declared output, because `prepare`
/// records `failed` for a step whose outputs never appear — a speculative
/// output is worse than no step, because it turns a missing declaration into
/// a permanently red status. That admits Node, which always writes
/// `node_modules/`, and uv, which always writes `.venv/`. It excludes most of
/// the rest on purpose: `cargo fetch` and `go mod download` populate
/// host-global stores and write nothing into the worktree, which is exactly
/// why a bare Rust or Go checkout already satisfies its gates and needs no
/// preparation. Those ecosystems get guidance instead of a step.
///
/// The draft is parsed by the real configuration reader before it is ever
/// returned, so `init` cannot emit a file that `prepare` would reject. The
/// reader is the only authority on what is valid; this function only decides
/// what is worth declaring.
/// The draft's three parts, kept separate because they are reported
/// differently: steps become a file, guidance becomes a check detail.
///
/// A guidance-only result must never become a file. The reader rejects a
/// configuration with no steps, so writing one would produce a draft that
/// `prepare status` immediately calls `invalid`.
struct PrepareDraftParts {
    runtimes: String,
    steps: String,
    guidance: Vec<String>,
    worktree_volume_shared_cache: bool,
}

#[derive(Clone, Copy)]
enum NodeRunner {
    Pnpm,
    Yarn,
    Npm,
}

// ── document / control helpers ───────────────────────────────────────

#[cfg(test)]
mod config_template_tests {
    use super::CONFIG_TEMPLATE;

    /// The template is a file maintainers edit by uncommenting lines, so both
    /// the shipped form and the push-as-you-go form must stay valid TOML.
    #[test]
    fn the_template_documents_push_session_branches_as_an_opt_in() {
        let shipped: toml::Value = CONFIG_TEMPLATE.parse().expect("shipped template parses");
        assert!(
            shipped.get("delivery").is_none(),
            "the policy must stay opt-in: {shipped:?}"
        );
        assert!(
            CONFIG_TEMPLATE
                .contains("#   [delivery] push_session_branches  true | false (default false")
        );
        assert!(CONFIG_TEMPLATE.contains("mode = \"verify-only\""));

        let opted_in = CONFIG_TEMPLATE
            .replace("# [delivery]\n", "[delivery]\n")
            .replace(
                "# push_session_branches = true\n",
                "push_session_branches = true\n",
            );
        let opted_in: toml::Value = opted_in.parse().expect("uncommented template parses");
        assert_eq!(
            opted_in["delivery"]["push_session_branches"].as_bool(),
            Some(true)
        );
    }
}

#[cfg(test)]
mod config_key_tests {
    use super::unknown_config_keys;

    /// A repository's `[cleanup]` table certifies as known: the certify
    /// table and the parser share one key list.
    #[test]
    fn a_cleanup_table_certifies_pass() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        std::fs::write(
            root.path().join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\nstrict = false\nignored_directory_sweep = false\n\
             delete_merged_session_branches = false\nvenv_markers = [\".env-check.json\"]\n\
             stale_session_auto_close = true\nunattended_unlinks_per_second = 1000\n",
        )
        .unwrap();
        let check = super::check_config_valid(root.path());
        assert_eq!(check.status, super::CheckStatus::Pass, "{}", check.detail);
        for key in crate::auto_cleanup::CLEANUP_CONFIG_KEYS {
            assert!(
                unknown(&format!("[cleanup]\n{key} = 1\n")).is_empty(),
                "{key}"
            );
        }
        assert_eq!(
            unknown("[cleanup]\nautoremove = true\n"),
            ["cleanup.autoremove"]
        );
    }

    #[test]
    fn runtime_sections_read_from_config_are_known() {
        assert!(
            unknown(
                "[main_checkout]\nauto_sync = true\nallow_filters = false\n\
                 sync_interval_minutes = 5\nbehind_threshold_commits = 10\n\
                 behind_threshold_hours = 2\n\
                 [session_freshen]\nmode = \"auto\"\nbehind_threshold_commits = 10\n\
                 behind_threshold_hours = 2\n\
                 [coordination]\nhooks_outside_lock = true\npre_push_hook_budget_seconds = 600\n\
                 session_hooks_hold_repository_lock = false\nmeasure_pr_merge_ref = false\n\
                 [console]\nmode = \"off\"\nport = 1\nport_end = 2\npool_limit = 3\nttl_seconds = 4\n\
                 [watch.prompts.review]\nbody = \"x\"\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn broker_telemetry_and_vcs_settings_are_known_but_typos_warn() {
        let config = "[telemetry]\nevents_rotation_bytes = 16384\n\
                      [vcs]\nbackend = \"auto\"\n\
                      [train]\nmax_size = 8\n\
                      [metrics]\nstarvation_rebase_count = 5\nstarvation_age_hours = 24\n";
        assert!(unknown(config).is_empty());
        assert_eq!(unknown("[vcs]\nbacked = \"git\"\n"), ["vcs.backed"]);
    }

    fn unknown(text: &str) -> Vec<String> {
        unknown_config_keys(&text.parse::<toml::Value>().unwrap())
    }

    /// `broker push` reads this key; certify must not call it unknown.
    #[test]
    fn standing_authorization_keys_are_known() {
        assert!(
            unknown(
                "[authorization]\nprepare_session_worktrees = false\n\
                 disposable_test_environments = true\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn push_session_branches_is_a_known_delivery_key() {
        assert!(unknown("[delivery]\npush_session_branches = true\n").is_empty());
        assert!(
            unknown("[delivery]\ndefault = \"pull_request\"\npush_session_branches = false\n")
                .is_empty()
        );
        assert_eq!(
            unknown("[delivery]\npush_everything = true\n"),
            ["delivery.push_everything"]
        );
    }

    #[test]
    fn issue_sets_policy_is_a_known_key() {
        assert!(unknown("[issue_workflows]\nissue_sets = \"allow\"\n").is_empty());
        assert_eq!(
            unknown("[issue_workflows]\nunknown = true\n"),
            ["issue_workflows.unknown"]
        );
    }

    #[test]
    fn broker_pr_open_as_is_a_known_nested_key() {
        assert!(unknown("[broker.pr]\nopen_as = \"ready\"\n").is_empty());
        assert!(unknown("[broker.pr]\nwatch_on_start = true\n").is_empty());
        assert_eq!(unknown("[broker.pr]\nopen = true\n"), ["broker.pr.open"]);
        assert_eq!(
            unknown("[broker]\nopen_as = \"ready\"\n"),
            ["broker.open_as"]
        );
        assert_eq!(unknown("broker = false\n"), ["broker"]);
    }

    #[test]
    fn supported_review_settings_are_known_but_typos_still_warn() {
        let config = r#"
[review]
run_on_push = true
run_on_push_budget_secs = 60
pr_size = { max_files = 14, max_changed_lines = 999 }
[review.classification]
[review.comments.example]
body = "example"
"#;
        assert!(unknown(config).is_empty());
        assert_eq!(
            unknown("[review]\nrun_on_pussh = true\n"),
            ["review.run_on_pussh"]
        );
    }

    #[test]
    fn session_guidance_is_a_known_key() {
        assert!(unknown("[session]\nguidance = [\"Commit often.\"]\n").is_empty());
        assert_eq!(unknown("[session]\nhints = []\n"), ["session.hints"]);
    }

    #[test]
    fn worktrees_root_and_floor_are_known_keys() {
        assert!(unknown("[worktrees]\nroot = \"/Volumes/T7/wt\"\nmin_free_bytes = 1\n").is_empty());
        assert!(unknown("[worktrees]\nmax_checkouts = 32\nsparse_paths = [\"src\"]\n").is_empty());
        assert_eq!(unknown("[worktrees]\npath = \"/x\"\n"), ["worktrees.path"]);
    }

    #[test]
    fn worktree_freshness_policy_is_a_known_key() {
        assert!(unknown("[worktree_freshness]\nmax_age_seconds = 900\n").is_empty());
        assert_eq!(
            unknown("[worktree_freshness]\nmax_age = 900\n"),
            ["worktree_freshness.max_age"]
        );
    }
}

#[cfg(test)]
mod config_counterpart_tests {
    use super::{CheckStatus, ensure_file};

    #[test]
    fn invalid_gitignore_is_preserved_and_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(".gitignore");
        std::fs::write(&path, [255, 0]).unwrap();
        assert_eq!(
            super::ensure_gitignore_block(tmp.path()).status,
            CheckStatus::Fail
        );
        assert_eq!(
            super::check_gitignore_contract(tmp.path()).status,
            CheckStatus::Fail
        );
        assert_eq!(std::fs::read(path).unwrap(), [255, 0]);
    }

    #[test]
    fn concurrent_creator_keeps_its_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("draft.toml");
        let check = ensure_file(&path, "test.config", || {
            std::fs::write(&path, "owner").unwrap();
            "draft".into()
        });
        assert_eq!(check.status, CheckStatus::Fail);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "owner");
        assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn scaffolding_keeps_an_existing_format_twin_without_writing_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join(".aethyme");
        std::fs::create_dir_all(&config_dir).unwrap();
        let yaml = config_dir.join("config.yaml");
        let toml = config_dir.join("config.toml");
        std::fs::write(&yaml, "schema: 1").unwrap();

        let check = ensure_file(&toml, "test.config", || "schema = 2".into());

        assert_eq!(check.status, CheckStatus::Pass);
        assert_eq!(std::fs::read(&yaml).unwrap(), b"schema: 1");
        assert!(!toml.exists());
    }

    #[cfg(unix)]
    #[test]
    fn scaffolding_refuses_an_unresolved_twin_without_writing_toml() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join(".aethyme");
        std::fs::create_dir_all(&config_dir).unwrap();
        symlink("missing-target", config_dir.join("config.yaml")).unwrap();
        let toml = config_dir.join("config.toml");

        let check = ensure_file(&toml, "test.config", || "schema = 2".into());

        assert_eq!(check.status, CheckStatus::Fail);
        assert!(!toml.exists());
    }
}

#[cfg(test)]
mod retention_certification_tests {
    use super::{CheckStatus, retention_certification_check};

    fn empty_health() -> crate::GcHealth {
        crate::GcHealth {
            deferred_checks: Vec::new(),
            policy: crate::RetentionPolicy::default(),
            retention_config_warnings: Vec::new(),
            pending_recovery_digest: None,
            candidate_rows: 0,
            candidate_files: 0,
            candidate_worktrees: 0,
            candidate_artifacts: 0,
            candidate_orphans: 0,
            estimated_reclaimable_bytes: 0,
            estimated_reclaimable_inodes: None,
            estimated_retained_bytes: 0,
            estimated_retained_inodes: None,
            estimated_blocked_bytes: 0,
            estimated_blocked_inodes: None,
            over_retained_bytes_budget: false,
            retained_bytes_deficit: 0,
            clears_retained_bytes_budget: true,
            reclaim_order: crate::ReclaimOrder::OldestFirst,
            budget_verdict: crate::BudgetVerdict::Within,
            unmeasured_directory_count: 0,
            artifact_worktrees_not_scanned: 0,
            sizes_measured_at_ms: None,
            blockers: 0,
            unclaimed_worktree_count: 0,
            unclaimed_worktree_bytes: 0,
            closed_worktrees: Default::default(),
        }
    }

    #[test]
    fn artifact_or_orphan_only_debt_never_certifies_as_clear() {
        let mut health = empty_health();
        assert_eq!(
            retention_certification_check(&health).status,
            CheckStatus::Pass
        );
        health.candidate_artifacts = 1;
        let artifacts = retention_certification_check(&health);
        assert_eq!(artifacts.status, CheckStatus::Warn);
        assert!(artifacts.detail.contains("1 artifacts"));
        health.candidate_artifacts = 0;
        health.candidate_orphans = 2;
        let orphans = retention_certification_check(&health);
        assert_eq!(orphans.status, CheckStatus::Warn);
        assert!(orphans.detail.contains("2 orphans"));
        health.candidate_orphans = 0;
        health.pending_recovery_digest = Some("fixture-digest".into());
        let pending = retention_certification_check(&health);
        assert_eq!(pending.status, CheckStatus::Warn);
        assert!(pending.detail.contains("gc apply --confirm fixture-digest"));
    }
}
