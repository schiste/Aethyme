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

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::broker::{Broker, BrokerOpError};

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

impl InitReport {
    pub fn certified(&self) -> bool {
        self.checks.iter().all(|c| c.status != CheckStatus::Fail)
    }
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

impl CertificationRepository {
    pub fn checkout_root(&self) -> &Path {
        &self.checkout_root
    }

    pub fn main_root(&self) -> &Path {
        &self.main_root
    }

    pub fn source_head(&self) -> Option<&str> {
        self.source_head.as_deref()
    }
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

/// Collect the repository-local facts used by [`certify`] without opening or
/// creating broker storage.
pub fn certification_facts(repo_hint: &Path) -> Result<CertificationFacts, BrokerOpError> {
    let mut checks = Vec::new();

    checks.push(check_git_version());
    checks.push(check_git_output());
    let (repo, checkout_root, main_root, source_head) = match crate::GitRepo::discover(repo_hint) {
        Ok(repo) => {
            let checkout_root = repo.root().to_path_buf();
            let main_root = repo.main_root()?;
            checks.push(Check {
                id: "certify.git-repo",
                status: CheckStatus::Pass,
                detail: "inside a git repository".into(),
            });
            let source_head = match repo.head_commit() {
                Ok(head) => {
                    checks.push(Check {
                        id: "certify.head-commit",
                        status: CheckStatus::Pass,
                        detail: "repository has at least one commit".into(),
                    });
                    Some(head)
                }
                Err(_) => {
                    checks.push(Check {
                        id: "certify.head-commit",
                        status: CheckStatus::Fail,
                        detail: "no commits yet — the broker needs a HEAD to diff against; \
                                 make an initial commit"
                            .into(),
                    });
                    None
                }
            };
            (repo, checkout_root, main_root, source_head)
        }
        Err(_) => {
            checks.push(Check {
                id: "certify.git-repo",
                status: CheckStatus::Fail,
                detail: "not a git repository — run `git init` and make one commit".into(),
            });
            return Ok(CertificationFacts {
                checks,
                repository: None,
            });
        }
    };
    checks.push(check_binary_shadowing());
    checks.push(check_binary_version(&main_root));

    checks.push(
        match aethyme_config::resolve_config_path(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) {
            Ok(Some(_)) => validate_gates(&checkout_root),
            Ok(None) => Check {
                id: "certify.gates",
                status: CheckStatus::Warn,
                detail: "no gates.toml — broker runs conflict-only (no verification); \
                     `aethyme broker advanced gates draft` can draft one"
                    .into(),
            },
            Err(error) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: format!("cannot safely resolve gates configuration: {error}"),
            },
        },
    );
    checks.push(check_config_valid(&checkout_root));
    checks.push(check_retention_policy(&checkout_root));
    checks.extend(check_enrollment_visibility(&repo, &checkout_root));
    checks.push(check_gitignore_contract(&checkout_root));
    checks.push(Check {
        id: "certify.agents-protocol",
        status: protocol_status(&checkout_root),
        detail: protocol_detail(&checkout_root),
    });
    checks.push(check_graph_enrollment(&checkout_root));

    Ok(CertificationFacts {
        checks,
        repository: Some(CertificationRepository {
            checkout_root,
            main_root,
            source_head,
        }),
    })
}

fn retention_certification_check(retention: &crate::GcHealth) -> Check {
    let pending = retention.pending_recovery_digest.is_some();
    let eligible = retention.candidate_rows
        + retention.candidate_files
        + retention.candidate_worktrees
        + retention.candidate_artifacts
        + retention.candidate_orphans;
    Check {
        id: "certify.retention",
        status: if pending || eligible > 0 {
            CheckStatus::Warn
        } else {
            CheckStatus::Pass
        },
        detail: if let Some(digest) = &retention.pending_recovery_digest {
            format!(
                "confirmed GC recovery is pending; resume with `aethyme broker gc apply --confirm {digest}`"
            )
        } else {
            format!(
                "{} eligible rows, {} files, {} worktrees, {} artifacts, {} orphans; {} reclaimable bytes; {} protected findings",
                retention.candidate_rows,
                retention.candidate_files,
                retention.candidate_worktrees,
                retention.candidate_artifacts,
                retention.candidate_orphans,
                retention.estimated_reclaimable_bytes,
                retention.blockers,
            )
        },
    }
}

/// The certification method: read-only, deterministic checks only.
pub fn certify(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let facts = certification_facts(repo_hint)?;
    let mut checks = facts.checks;
    let Some(repository) = facts.repository else {
        return Ok(InitReport {
            check_mode: true,
            checks,
        });
    };

    // Broker state: verified only when it exists (certification creates
    // nothing — the db appears on first adopt/scaffold use).
    let db_path = repository.main_root.join(crate::BROKER_DB_RELPATH);
    if db_path.exists() {
        let mut broker = Broker::open(&repository.main_root)?;
        let report = broker.doctor()?;
        checks.push(Check {
            id: "certify.broker-db",
            status: if report.integrity == "ok" {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            detail: format!("integrity: {}", report.integrity),
        });
        checks.push(retention_certification_check(&report.retention));
        for id in &report.missing_worktrees {
            checks.push(Check {
                id: "certify.missing-worktree",
                status: CheckStatus::Warn,
                detail: format!("session {id} worktree is missing (cleanup or re-adopt)"),
            });
        }
    } else {
        checks.push(Check {
            id: "certify.broker-db",
            status: CheckStatus::Warn,
            detail: "broker database not created yet (appears on first adopt)".into(),
        });
    }

    Ok(InitReport {
        check_mode: true,
        checks,
    })
}

fn check_graph_enrollment(checkout_root: &Path) -> Check {
    let fragments_present = checkout_root.join(".aethyme/graph").is_dir();
    match crate::GraphIntegrityPolicy::load(checkout_root) {
        Ok(policy) if policy.enforces_committed_fragments() && fragments_present => Check {
            id: "certify.graph",
            status: CheckStatus::Pass,
            detail: "authoritative graph fragments are present; use `aethyme graph status --repo .` for exact-tree freshness"
                .into(),
        },
        Ok(policy) if policy.enforces_committed_fragments() => Check {
            id: "certify.graph",
            status: CheckStatus::Warn,
            detail: "graph authority is enabled but fragments are not committed; commit enrollment, then review `aethyme graph refresh plan --repo . --diff`"
                .into(),
        },
        Ok(_) if fragments_present => Check {
            id: "certify.graph",
            status: CheckStatus::Warn,
            detail: "graph fragments exist while graph authority is disabled; review repository policy before relying on them"
                .into(),
        },
        Ok(_) => Check {
            id: "certify.graph",
            status: CheckStatus::Skipped,
            detail: "graph authority disabled (optional); default deployment performs no graph generation"
                .into(),
        },
        Err(error) => Check {
            id: "certify.graph",
            status: CheckStatus::Fail,
            detail: format!("invalid graph policy: {error}"),
        },
    }
}

fn check_retention_policy(main_root: &Path) -> Check {
    match crate::load_retention_policy(main_root) {
        Ok(policy) => Check {
            id: "certify.retention-policy",
            status: CheckStatus::Pass,
            detail: format!(
                "retention schema {} valid; startup recovery budget {}ms",
                policy.schema_version, policy.startup_budget_ms
            ),
        },
        Err(error) => Check {
            id: "certify.retention-policy",
            status: CheckStatus::Fail,
            detail: error.to_string(),
        },
    }
}

/// Fixed broker scaffolding plus a managed README learning section.
/// Config, ignore rules and database schema are repository-independent;
/// README updates preserve repository prose outside the owned section.
/// Adaptive generation (gates drafting, docs, charts) lives elsewhere.
pub fn scaffold(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let mut checks = Vec::new();
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root().to_path_buf();
    let main_root = repo.main_root()?;

    checks.push(ensure_file(
        &checkout_root.join(".aethyme/config.toml"),
        "scaffold.config-toml",
        || CONFIG_TEMPLATE.to_string(),
    ));
    checks.push(ensure_file(
        &repo.git_common_dir()?.join(ACTIVATION_MARKER_RELPATH),
        "scaffold.shared-activation",
        || ACTIVATION_MARKER_CONTENT.to_string(),
    ));
    checks.push(ensure_gitignore_block(&checkout_root));
    checks.push(
        match aethyme_enhance::readme::ensure_guidance(&checkout_root) {
            Ok(action) => Check {
                id: "scaffold.readme-skills",
                status: if action.action == "unchanged" {
                    CheckStatus::Pass
                } else {
                    CheckStatus::Created
                },
                detail: format!(
                    "{}: {} skill-learning guidance; existing prose preserved",
                    action.relative_path, action.action
                ),
            },
            Err(detail) => Check {
                id: "scaffold.readme-skills",
                status: CheckStatus::Fail,
                detail,
            },
        },
    );

    let db_existed = main_root.join(crate::BROKER_DB_RELPATH).exists();
    let store = crate::BrokerStore::open_in_repo(&main_root)?;
    let integrity = store.integrity_check()?;
    checks.push(Check {
        id: "scaffold.broker-db",
        status: if integrity != "ok" {
            CheckStatus::Fail
        } else if db_existed {
            CheckStatus::Pass
        } else {
            CheckStatus::Created
        },
        detail: format!("integrity: {integrity}"),
    });

    Ok(InitReport {
        check_mode: false,
        checks,
    })
}

/// Checkout-local scaffolding for an opt-in Aethyme activation.
///
/// This intentionally omits the tracked `.gitignore` contract. The caller
/// owns local Git exclusions, while broker configuration, gate drafts, and
/// the database retain their ordinary repository-relative locations so the
/// rest of the broker needs no local-mode branches.
pub fn scaffold_local(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let mut checks = Vec::new();
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root().to_path_buf();
    let main_root = repo.main_root()?;

    checks.push(ensure_file(
        &checkout_root.join(".aethyme/config.toml"),
        "scaffold-local.config-toml",
        || CONFIG_TEMPLATE.to_string(),
    ));
    checks.push(ensure_file(
        &repo.git_common_dir()?.join(ACTIVATION_MARKER_RELPATH),
        "scaffold-local.shared-activation",
        || ACTIVATION_MARKER_CONTENT.to_string(),
    ));

    let db_existed = main_root.join(crate::BROKER_DB_RELPATH).exists();
    let store = crate::BrokerStore::open_in_repo(&main_root)?;
    let integrity = store.integrity_check()?;
    checks.push(Check {
        id: "scaffold-local.broker-db",
        status: if integrity != "ok" {
            CheckStatus::Fail
        } else if db_existed {
            CheckStatus::Pass
        } else {
            CheckStatus::Created
        },
        detail: format!("integrity: {integrity}"),
    });

    Ok(InitReport {
        check_mode: false,
        checks,
    })
}

/// Adaptive gate drafting (`aethyme broker advanced gates draft`): sniff the
/// repo's manifests and write a draft gates.toml. Never overwrites.
/// NOT scaffolding, NOT certification — output depends on the repo.
pub fn draft_gates(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root();
    let check = match draft_gate_config(checkout_root) {
        Some(draft) => ensure_file(
            &checkout_root.join(".aethyme/gates.toml"),
            "gates.draft",
            || draft,
        ),
        None if aethyme_config::config_exists(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) =>
        {
            Check {
                id: "gates.draft",
                status: CheckStatus::Pass,
                detail: ".aethyme/gates.toml present (never overwritten)".into(),
            }
        }
        None => Check {
            id: "gates.draft",
            status: CheckStatus::Warn,
            detail: "no manifests recognized — define .aethyme/gates.toml yourself; \
                     until then the broker runs conflict-only (no verification)"
                .into(),
        },
    };
    Ok(InitReport {
        check_mode: false,
        checks: vec![check],
    })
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

impl GuidedInitReport {
    pub fn certified(&self) -> bool {
        self.certify.certified()
            && self.scaffold.as_ref().is_none_or(InitReport::certified)
            && self.gates.as_ref().is_none_or(InitReport::certified)
            && self.prepare.as_ref().is_none_or(InitReport::certified)
    }
}

/// `aethyme init` — one guided pass over the whole setup: certify
/// (read-only), then scaffold (deterministic, only-if-missing writes),
/// then gate drafting and preparation drafting (adaptive, each only when
/// its file does not exist yet). Pure composition of the phases above —
/// init adds no setup logic of its own, which is what makes a second run a
/// no-op.
pub fn guided_init(repo_hint: &Path) -> Result<GuidedInitReport, BrokerOpError> {
    let certify = certify(repo_hint)?;
    if !certify.certified() {
        return Ok(GuidedInitReport {
            certify,
            scaffold: None,
            gates: None,
            prepare: None,
            changed: false,
            readiness: crate::inspect_repository_readiness(repo_hint),
        });
    }
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let main_root = repo.main_root()?;
    let had_gates =
        aethyme_config::config_exists(&main_root.join(aethyme_config::CONFIG_DIR), "gates");
    let had_prepare =
        aethyme_config::config_exists(&main_root.join(aethyme_config::CONFIG_DIR), "prepare");
    let scaffold = scaffold(repo_hint)?;
    let gates = if had_gates {
        None
    } else {
        Some(draft_gates(repo_hint)?)
    };
    let prepare = if had_prepare {
        None
    } else {
        Some(draft_prepare(repo_hint)?)
    };
    let changed = scaffold
        .checks
        .iter()
        .chain(gates.iter().flat_map(|report| report.checks.iter()))
        .chain(prepare.iter().flat_map(|report| report.checks.iter()))
        .any(|check| check.status == CheckStatus::Created);
    Ok(GuidedInitReport {
        certify,
        scaffold: Some(scaffold),
        gates,
        prepare,
        changed,
        readiness: crate::inspect_repository_readiness(repo_hint),
    })
}

/// Current config.toml schema. The top-level `schema` key is optional;
/// absent means "schema 1".
pub const CONFIG_SCHEMA_VERSION: i64 = 1;

/// The known schema-1 surface: (section, keys). Anything outside this
/// list (or the top-level `schema` key) certifies with a WARN, never a
/// FAIL — configs written for a newer schema must keep working here.
const CONFIG_KNOWN_KEYS: &[(&str, &[&str])] = &[
    ("promote", &["mode", "branch"]),
    ("delivery", &["default", "push_session_branches"]),
    ("merge_acceptance", &["required_gates", "required_reviews"]),
    ("telemetry", &["events_rotation_bytes"]),
    ("vcs", &["backend"]),
    ("train", &["max_size"]),
    (
        "metrics",
        &["starvation_rebase_count", "starvation_age_hours"],
    ),
    (
        "authorization",
        &["prepare_session_worktrees", "disposable_test_environments"],
    ),
    ("issue_workflows", &["issue_sets"]),
    (
        "automation",
        &[
            "issues",
            "issue_labels",
            "issues_per_day",
            "issue_comment_interval_minutes",
        ],
    ),
    ("broker", &["pr"]),
    (
        "leases",
        &["ignore", "routing", "overlap_diffs", "overlap_impact"],
    ),
    ("graph", &["authority", "repository"]),
    (
        "review",
        &[
            "schema_version",
            "enabled",
            "provider",
            "evidence_adapter",
            "required_approvals",
            "evidence_check_name",
            "evidence_app_slug",
            "unlock_adapter",
            "unlock_label",
            "workflow",
            "run_on_push",
            "run_on_push_budget_secs",
            "trigger",
            "routing",
            "reporting",
            "projection",
            "classification",
            "comments",
            "pr_size",
            "boundaries",
            "file_rules",
        ],
    ),
    ("collaboration", crate::collaboration_submit::KNOWN_SETTINGS),
    (
        "worktrees",
        &["root", "min_free_bytes", "max_checkouts", "sparse_paths"],
    ),
    ("worktree_freshness", &["max_age_seconds"]),
    ("command_temp", &["enabled"]),
    ("knowledge", &["enabled"]),
    ("node", &["compile_cache"]),
    ("session", &["guidance"]),
    (
        "session_freshen",
        &["mode", "behind_threshold_commits", "behind_threshold_hours"],
    ),
    (
        "remote_branches",
        &["delete_merged", "scan_per_run", "max_deletions_per_run"],
    ),
    // The one list the `[cleanup]` parser also enforces.
    ("cleanup", crate::auto_cleanup::CLEANUP_CONFIG_KEYS),
    (
        "main_checkout",
        &[
            "auto_sync",
            "allow_filters",
            "sync_interval_minutes",
            "behind_threshold_commits",
            "behind_threshold_hours",
        ],
    ),
    (
        "coordination",
        &[
            "hooks_outside_lock",
            "pre_push_hook_budget_seconds",
            "session_hooks_hold_repository_lock",
            "measure_pr_merge_ref",
        ],
    ),
    (
        "console",
        &["mode", "port", "port_end", "pool_limit", "ttl_seconds"],
    ),
    ("watch", &["prompts"]),
    // `git_read`: `in_process = false` forces the `git` program everywhere.
    ("git", &["in_process"]),
];

fn check_enrollment_visibility(repo: &crate::GitRepo, checkout_root: &Path) -> Vec<Check> {
    let marker = repo
        .git_common_dir()
        .map(|common| common.join(ACTIVATION_MARKER_RELPATH));
    let activation = match marker.as_ref().map(std::fs::read_to_string) {
        Ok(Ok(content)) if content == ACTIVATION_MARKER_CONTENT => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Pass,
            detail: "shared Git metadata marks broker coordination as required".into(),
        },
        Ok(Ok(_)) => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Fail,
            detail: "shared enrollment marker is invalid; re-run `aethyme broker advanced scaffold`"
                .into(),
        },
        _ => Check {
            id: "certify.shared-activation",
            status: CheckStatus::Warn,
            detail: "shared enrollment marker is absent; sibling worktrees cannot discover local enrollment until `aethyme broker advanced scaffold` runs".into(),
        },
    };
    let activated = activation.status == CheckStatus::Pass;
    let checkout = if !activated {
        Check {
            id: "certify.checkout-enrollment",
            status: CheckStatus::Pass,
            detail: "repository is not activated in shared Git metadata".into(),
        }
    } else {
        match aethyme_config::resolve_config_path(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "config",
        ) {
            Ok(Some(_)) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Pass,
                detail: "this checkout contains the enrollment configuration".into(),
            },
            Ok(None) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Warn,
                detail: "repository is enrolled locally, but this checkout does not contain the enrollment commit; do not commit or publish from this checkout"
                    .into(),
            },
            Err(error) => Check {
                id: "certify.checkout-enrollment",
                status: CheckStatus::Fail,
                detail: format!("cannot safely resolve enrollment configuration: {error}"),
            },
        }
    };

    let upstream_ref = repo
        .symbolic_ref("refs/remotes/origin/HEAD")
        .or_else(|| repo.tracking_upstream().map(|(name, _)| name));
    let upstream = match (activated, upstream_ref) {
        (false, _) => Check {
            id: "certify.upstream-enrollment",
            status: CheckStatus::Skipped,
            detail: "shared enrollment is not active".into(),
        },
        (true, None) => Check {
            id: "certify.upstream-enrollment",
            status: CheckStatus::Warn,
            detail: "no local remote-default ref is available; fetch and certify again before first publication".into(),
        },
        (true, Some(reference)) => match aethyme_config::candidate_relpaths("config")
            .iter()
            .try_fold(false, |found, relpath| {
                Ok::<_, crate::GitError>(found || repo.path_exists_at(&reference, relpath)?)
            }) {
            Ok(true) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Pass,
                detail: format!("{reference} contains the enrollment configuration"),
            },
            Ok(false) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Warn,
                detail: format!(
                    "enrollment is absent from {reference}; sibling worktrees based on upstream remain unenrolled — submit the enrollment and publish it to {reference}"
                ),
            },
            Err(error) => Check {
                id: "certify.upstream-enrollment",
                status: CheckStatus::Warn,
                detail: format!("cannot inspect {reference}: {error}"),
            },
        },
    };
    vec![activation, checkout, upstream]
}

fn check_config_valid(main_root: &Path) -> Check {
    // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    let text = match aethyme_config::read_config_toml(
        &main_root.join(aethyme_config::CONFIG_DIR),
        "config",
    ) {
        Ok(Some((_, text))) => text,
        Ok(None) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Warn,
                detail: "no config.toml — defaults apply (verify-only, aethyme/integration)".into(),
            };
        }
        Err(error) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config invalid: {error}"),
            };
        }
    };
    let value = match text.parse::<toml::Value>() {
        Ok(value) => value,
        Err(err) => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config.toml invalid: {err}"),
            };
        }
    };
    // Certify with the runtime policy loaders, not a second approximation of
    // their schema. In particular, supported review tables are not "ignored".
    if value.get("review").is_some_and(|review| !review.is_table()) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: "config.toml invalid: review must be a table".into(),
        };
    }
    let review_checks = [
        crate::review_trigger::ReviewTriggerPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::review_backend::ReviewRoutingPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::review_report::ReviewReportingPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
        crate::pr_projection::PrProjectionPolicy::load(main_root)
            .map(|_| ())
            .map_err(|error| error.to_string()),
    ];
    if let Some(error) = review_checks.into_iter().find_map(Result::err) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: format!("config.toml invalid: {error}"),
        };
    }
    match crate::collaboration_submit::setting_from_text(Some(&text)) {
        crate::collaboration_submit::Setting::Off => {}
        crate::collaboration_submit::Setting::On { project, .. } => {
            if let Err(error) = project {
                return Check {
                    id: "certify.config",
                    status: CheckStatus::Fail,
                    detail: format!("config.toml invalid: {error}"),
                };
            }
        }
        crate::collaboration_submit::Setting::Unsupported { detail, .. } => {
            return Check {
                id: "certify.config",
                status: CheckStatus::Fail,
                detail: format!("config.toml invalid: {detail}"),
            };
        }
    }
    if let Some(error) = invalid_collaboration_descriptor_pointer(&value) {
        return Check {
            id: "certify.config",
            status: CheckStatus::Fail,
            detail: format!("config.toml invalid: {error}"),
        };
    }
    let unknown = unknown_config_keys(&value);
    if !unknown.is_empty() {
        return Check {
            id: "certify.config",
            status: CheckStatus::Warn,
            detail: format!(
                "config.toml has unknown key(s): {} — ignored by this \
                 version (schema {CONFIG_SCHEMA_VERSION}); typo, or a \
                 newer schema?",
                unknown.join(", ")
            ),
        };
    }
    Check {
        id: "certify.config",
        status: CheckStatus::Pass,
        detail: format!("config.toml valid (schema {CONFIG_SCHEMA_VERSION})"),
    }
}

/// The descriptor pointer is optional for capture-only config, but when
/// present project binding only accepts the canonical contracts path.
fn invalid_collaboration_descriptor_pointer(value: &toml::Value) -> Option<String> {
    let descriptor = value.get("collaboration")?.as_table()?.get("descriptor")?;
    match descriptor {
        toml::Value::String(pointer)
            if pointer
                == aethyme_contracts::experimental_v0::project_identity::PROJECT_DESCRIPTOR_PATH =>
        {
            None
        }
        toml::Value::String(_) => Some(format!(
            "[collaboration] descriptor must be exactly {:?}",
            aethyme_contracts::experimental_v0::project_identity::PROJECT_DESCRIPTOR_PATH
        )),
        other => Some(format!(
            "[collaboration] descriptor must be a string, not {}",
            other.type_str()
        )),
    }
}

/// Dotted paths of keys outside the known schema-1 surface, sorted for
/// deterministic reports. A non-integer or unrecognized `schema` value
/// is reported as unknown too (still warn-only).
fn unknown_config_keys(value: &toml::Value) -> Vec<String> {
    let mut unknown = Vec::new();
    let Some(table) = value.as_table() else {
        return unknown;
    };
    for (key, entry) in table {
        if key == "schema" {
            if entry.as_integer() != Some(CONFIG_SCHEMA_VERSION) {
                unknown.push(format!("schema = {entry}"));
            }
            continue;
        }
        match CONFIG_KNOWN_KEYS.iter().find(|(section, _)| section == key) {
            None => unknown.push(key.clone()),
            Some((_, known)) if key == "broker" => {
                let Some(section) = entry.as_table() else {
                    unknown.push("broker".into());
                    continue;
                };
                for (inner, value) in section {
                    if !known.contains(&inner.as_str()) {
                        unknown.push(format!("broker.{inner}"));
                        continue;
                    }
                    if inner != "pr" {
                        continue;
                    }
                    let Some(pr) = value.as_table() else {
                        unknown.push("broker.pr".into());
                        continue;
                    };
                    for leaf in pr.keys() {
                        if !matches!(leaf.as_str(), "open_as" | "watch_on_start") {
                            unknown.push(format!("broker.pr.{leaf}"));
                        }
                    }
                }
            }
            Some((_, known)) => {
                if let Some(section) = entry.as_table() {
                    for inner in section.keys() {
                        if !known.contains(&inner.as_str()) {
                            unknown.push(format!("{key}.{inner}"));
                        }
                    }
                }
            }
        }
    }
    unknown.sort();
    unknown
}

// Only a missing file can be initialized from an empty document.
fn read_gitignore(path: &Path, id: &'static str) -> Result<Option<String>, Check> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Check {
            id,
            status: CheckStatus::Fail,
            detail: format!("cannot read .gitignore: {error}"),
        }),
    }
}

fn check_gitignore_contract(main_root: &Path) -> Check {
    let existing = match read_gitignore(&main_root.join(".gitignore"), "certify.gitignore") {
        Ok(contents) => contents.unwrap_or_default(),
        Err(check) => return check,
    };
    let managed_block = crate::runtime_paths::managed_gitignore_block();
    let satisfied = gitignore_contract_satisfied(&existing, &managed_block);
    if satisfied {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Pass,
            detail: ".gitignore covers broker runtime state".into(),
        }
    } else if has_unterminated_managed_gitignore_block(&existing) {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Warn,
            detail: UNTERMINATED_MANAGED_BLOCK_DETAIL.into(),
        }
    } else {
        Check {
            id: "certify.gitignore",
            status: CheckStatus::Warn,
            detail: ".gitignore is missing broker entries — \
                     `aethyme broker advanced scaffold` appends the managed block"
                .into(),
        }
    }
}

// ── certify helpers ──────────────────────────────────────────────────

fn check_git_version() -> Check {
    let output = std::process::Command::new("git").arg("--version").output();
    let Ok(output) = output else {
        return Check {
            id: "certify.git-version",
            status: CheckStatus::Fail,
            detail: "git not found on PATH".into(),
        };
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text
        .split_whitespace()
        .nth(2)
        .unwrap_or_default()
        .to_string();
    let mut parts = version.split('.').filter_map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let minimum = crate::release_compatibility::minimum_git_version_parts();
    if (major, minor) >= minimum {
        Check {
            id: "certify.git-version",
            status: CheckStatus::Pass,
            detail: format!(
                "git {version} (≥ {} required for merge simulation)",
                crate::MINIMUM_GIT_VERSION
            ),
        }
    } else {
        Check {
            id: "certify.git-version",
            status: CheckStatus::Fail,
            detail: format!(
                "git {version} — merge simulation needs git ≥ {}",
                crate::MINIMUM_GIT_VERSION
            ),
        }
    }
}

fn check_git_output() -> Check {
    // Deliberately not a second probe. The dirtiness predicates refuse to
    // answer when git output is rewritten, and an operator reading `certify`
    // is trying to find out whether that refusal will fire -- two
    // independent implementations of "is this git honest" could answer that
    // question differently, which is the one outcome nobody could debug.
    match crate::git::git_output_trust() {
        crate::git::GitOutputTrust::Undecorated { resolved, bypassed } if bypassed.is_empty() => {
            Check {
                id: "certify.git-output",
                status: CheckStatus::Pass,
                detail: format!(
                    "git preserves known-empty porcelain output (resolved: {})",
                    resolved.display()
                ),
            }
        }
        // The broker routed around the wrapper and, since #177, drops its
        // directory from the PATH it hands gate commands. The machine still
        // has one, and everything the operator runs by hand still meets it --
        // so this stays visible, as a warning rather than a failure, because
        // nothing the broker decides is wrong and failing CI over someone
        // else's PATH would be false.
        crate::git::GitOutputTrust::Undecorated { resolved, bypassed } => Check {
            id: "certify.git-output",
            status: CheckStatus::Warn,
            detail: format!(
                "git output is rewritten earlier on PATH ({}); the broker uses {} instead \
                 and keeps the wrapper out of gate PATH, but your own shell still resolves \
                 it -- remove the wrapper",
                crate::git::join_reasons(bypassed),
                resolved.display()
            ),
        },
        crate::git::GitOutputTrust::Decorated { detail } => Check {
            id: "certify.git-output",
            status: CheckStatus::Fail,
            detail: detail.clone(),
        },
        crate::git::GitOutputTrust::Indeterminate { detail } => Check {
            id: "certify.git-output",
            status: CheckStatus::Skipped,
            detail: detail.clone(),
        },
    }
}

fn check_binary_shadowing() -> Check {
    // If `aethyme` on PATH resolves somewhere other than the running
    // binary, a pip entrypoint (or stale build) is shadowing it (#31).
    let current = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let on_path = which_aethyme().and_then(|p| p.canonicalize().ok());
    match (current, on_path) {
        (Some(current), Some(on_path)) if current == on_path => Check {
            id: "certify.binary-path",
            status: CheckStatus::Pass,
            detail: "the running aethyme is the one on PATH".into(),
        },
        (_, None) => Check {
            id: "certify.binary-path",
            status: CheckStatus::Warn,
            detail: "aethyme is not on PATH — agents will need the full binary path".into(),
        },
        (_, Some(on_path)) => Check {
            id: "certify.binary-path",
            status: CheckStatus::Warn,
            detail: format!(
                "PATH resolves aethyme to {} — a different binary shadows this one (#31)",
                on_path.display()
            ),
        },
    }
}

fn check_binary_version(main_root: &Path) -> Check {
    let report = crate::version::inspect_version(main_root);
    let status = match report.status {
        crate::VersionDriftStatus::BehindIntegration
        | crate::VersionDriftStatus::ReleaseBehindIntegration
        | crate::VersionDriftStatus::Unknown => CheckStatus::Warn,
        crate::VersionDriftStatus::Current
        | crate::VersionDriftStatus::AheadOfIntegration
        | crate::VersionDriftStatus::NotAethymeSource => CheckStatus::Pass,
    };
    Check {
        id: "certify.binary-version",
        status,
        detail: report.message,
    }
}

fn which_aethyme() -> Option<std::path::PathBuf> {
    which_program("aethyme")
}

fn which_program(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    let cwd = std::env::current_dir().ok()?;
    std::env::split_paths(&path)
        .map(|dir| {
            let dir = if dir.is_absolute() {
                dir
            } else {
                cwd.join(dir)
            };
            dir.join(program)
        })
        .find(|candidate| is_executable_file(candidate))
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

// ── regulate helpers ─────────────────────────────────────────────────

/// The file already standing in for `path`: itself, or for a `.aethyme`
/// configuration file any format twin (#1223), so scaffolding a TOML default
/// never creates a second, ambiguous twin beside a YAML file.
fn existing_counterpart(
    path: &Path,
) -> Result<Option<std::path::PathBuf>, aethyme_config::ConfigSourceError> {
    let Some(dir) = path.parent() else {
        return Ok(path.exists().then(|| path.to_path_buf()));
    };
    let is_config_dir = dir
        .file_name()
        .is_some_and(|name| name == aethyme_config::CONFIG_DIR);
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Ok(path.exists().then(|| path.to_path_buf()));
    };
    if is_config_dir
        && aethyme_config::ConfigFormat::from_path(path).is_some()
        && aethyme_config::CONFIG_STEMS.contains(&stem)
    {
        return aethyme_config::resolve_config_path(dir, stem);
    }
    Ok(path.exists().then(|| path.to_path_buf()))
}

// Publish a complete draft only if the destination is still free.
// Preserve normal create permissions (including the process umask).
fn publish_new(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut temp = builder.prefix(".aethyme-init-").tempfile_in(parent)?;
    temp.write_all(contents.as_bytes())?;
    temp.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

fn ensure_file(path: &Path, id: &'static str, generate: impl FnOnce() -> String) -> Check {
    let existing = match existing_counterpart(path) {
        Ok(existing) => existing,
        Err(error) => {
            return Check {
                id,
                status: CheckStatus::Fail,
                detail: format!("cannot safely inspect {} ({})", rel(path), error.code()),
            };
        }
    };
    if let Some(existing) = existing {
        return Check {
            id,
            status: CheckStatus::Pass,
            detail: format!("{} present (never overwritten)", rel(&existing)),
        };
    }
    let draft = generate();
    match publish_new(path, &draft) {
        Ok(()) => Check {
            id,
            status: CheckStatus::Created,
            detail: format!("{} written — review the draft", rel(path)),
        },
        Err(err) => Check {
            id,
            status: CheckStatus::Fail,
            detail: format!("cannot write {}: {err}", rel(path)),
        },
    }
}

fn rel(path: &Path) -> String {
    // Reports never contain absolute paths (determinism across machines):
    // show from the `.aethyme`/repo-relative tail.
    let text = path.to_string_lossy();
    match text.rfind(".aethyme/") {
        Some(idx) => text[idx..].to_string(),
        None => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| text.into_owned()),
    }
}

fn ensure_gitignore_block(main_root: &Path) -> Check {
    let path = main_root.join(".gitignore");
    let original = match read_gitignore(&path, "scaffold.gitignore") {
        Ok(contents) => contents,
        Err(check) => return check,
    };
    let creating = original.is_none();
    let existing = original.unwrap_or_default();
    let managed_block = crate::runtime_paths::managed_gitignore_block();
    // A hand-maintained file without a managed block may still qualify when
    // every runtime path is ignored. A present managed block is always upgraded.
    if gitignore_contract_satisfied(&existing, &managed_block) {
        return Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Pass,
            detail: ".gitignore covers broker runtime state".into(),
        };
    }
    if has_unterminated_managed_gitignore_block(&existing) {
        // Appending a second block here would make the next run's range
        // span from this orphaned begin marker to the appended end marker,
        // and replacing that range would delete the maintainer's rules in
        // between. Refuse instead of guessing where the block was meant to end.
        return Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Fail,
            detail: UNTERMINATED_MANAGED_BLOCK_DETAIL.into(),
        };
    }
    let (updated, detail) =
        if let Some(updated) = replace_managed_gitignore_block(&existing, &managed_block) {
            (updated, "updated the aethyme-broker block in .gitignore")
        } else {
            let mut updated = existing;
            if !updated.is_empty() && !updated.ends_with('\n') {
                updated.push('\n');
            }
            if !updated.is_empty() {
                updated.push('\n');
            }
            updated.push_str(&managed_block);
            (updated, "appended the aethyme-broker block to .gitignore")
        };
    let written = if creating {
        publish_new(&path, &updated)
    } else {
        std::fs::write(&path, updated)
    };
    match written {
        Ok(()) => Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Created,
            detail: detail.into(),
        },
        Err(err) => Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Fail,
            detail: format!("cannot update .gitignore: {err}"),
        },
    }
}

const UNTERMINATED_MANAGED_BLOCK_DETAIL: &str = ".gitignore has `# aethyme-broker:begin` without a following \
     `# aethyme-broker:end`; add the end marker after the managed entries \
     (or delete the begin marker), then rerun";

fn has_unterminated_managed_gitignore_block(existing: &str) -> bool {
    existing.contains(crate::runtime_paths::MANAGED_GITIGNORE_BEGIN_MARKER)
        && managed_gitignore_block_range(existing).is_none()
}

fn gitignore_contract_satisfied(existing: &str, managed_block: &str) -> bool {
    if let Some((start, end)) = managed_gitignore_block_range(existing) {
        return existing[start..end].lines().eq(managed_block.lines());
    }
    if has_unterminated_managed_gitignore_block(existing) {
        return false;
    }
    managed_block
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .all(|required| existing.lines().any(|have| have.trim() == required))
}

fn managed_gitignore_block_range(existing: &str) -> Option<(usize, usize)> {
    let start = existing.find(crate::runtime_paths::MANAGED_GITIGNORE_BEGIN_MARKER)?;
    let end_marker =
        start + existing[start..].find(crate::runtime_paths::MANAGED_GITIGNORE_END_LINE)?;
    let mut end = end_marker + crate::runtime_paths::MANAGED_GITIGNORE_END_LINE.len();
    if existing.as_bytes().get(end) == Some(&b'\r') {
        end += 1;
    }
    if existing.as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    Some((start, end))
}

fn replace_managed_gitignore_block(existing: &str, managed_block: &str) -> Option<String> {
    let (start, end) = managed_gitignore_block_range(existing)?;
    let mut updated = String::with_capacity(existing.len() + managed_block.len());
    updated.push_str(&existing[..start]);
    updated.push_str(managed_block);
    updated.push_str(&existing[end..]);
    Some(updated)
}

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

/// Deterministic gates.toml draft from manifest sniffing. Detectors run
/// in fixed order; every generated gate is commented as a draft. Detection
/// is deliberately coarse — the draft is a starting point, not a verdict.
/// Returns `None` when no manifests were recognized (no file is written).
pub fn draft_gate_config(main_root: &Path) -> Option<String> {
    let mut gates = String::from(
        "# Draft generated by `aethyme init` from this repo's manifests.\n\
         # REVIEW EVERY GATE: commands, triggers, and cost tiers are guesses.\n\
         # Rules: commands run with cwd = the worktree under test (bare —\n\
         # no venv/node_modules); gate outputs must be gitignored.\n\
         # Set this to true only after reviewing every command and trigger.\n\
         reviewed = false\n",
    );
    let mut found = false;
    let mut found_test_gate = false;

    // Detector order is fixed: cargo, go, node, python, then Makefile
    // fallback. Never reorder — determinism contract.
    if manifest_exists(main_root, &["Cargo.toml", "rust/Cargo.toml"]) {
        found = true;
        found_test_gate = true;
        let manifest = if main_root.join("Cargo.toml").exists() {
            "Cargo.toml"
        } else {
            "rust/Cargo.toml"
        };
        let _ = write!(
            gates,
            "\n[[gate]]\nname = \"cargo-test\"\ncommand = \"cargo test --workspace --quiet --manifest-path {manifest}\"\ncost = 3\ntimeout_seconds = 1800\ntriggers = [\"**/*.rs\", \"**/Cargo.toml\"]\n"
        );
    }
    if manifest_exists(main_root, &["go.mod"]) {
        found = true;
        found_test_gate = true;
        gates.push_str(
            "\n[[gate]]\nname = \"go-test\"\ncommand = \"go test ./...\"\ncost = 2\ntimeout_seconds = 900\ntriggers = [\"**/*.go\", \"go.mod\", \"go.sum\"]\n",
        );
    }
    if let Some(scripts) = package_json_scripts(main_root) {
        if scripts.iter().any(|script| script == "lint") {
            found = true;
            let command = node_script_command(main_root, "lint");
            let _ = write!(
                gates,
                "\n[[gate]]\nname = \"js-lint\"\ncommand = \"{command}\"\ncost = 1\ntimeout_seconds = 300\ntriggers = [\"**/*.js\", \"**/*.jsx\", \"**/*.ts\", \"**/*.tsx\", \"package.json\"]\n"
            );
        }
        if scripts.iter().any(|script| script == "test") {
            found = true;
            found_test_gate = true;
            let command = node_script_command(main_root, "test");
            let _ = write!(
                gates,
                "\n[[gate]]\nname = \"js-test\"\ncommand = \"{command}\"\ncost = 2\ntimeout_seconds = 900\ntriggers = [\"**/*.js\", \"**/*.jsx\", \"**/*.ts\", \"**/*.tsx\", \"package.json\"]\n"
            );
        }
    }
    if let Ok(pyproject) = std::fs::read_to_string(main_root.join("pyproject.toml")) {
        if pyproject.contains("ruff") {
            found = true;
            gates.push_str(
                "\n[[gate]]\nname = \"ruff\"\ncommand = \"python3 -m ruff check .\"\ncost = 1\ntimeout_seconds = 300\ntriggers = [\"**/*.py\", \"pyproject.toml\"]\n",
            );
        }
        if pyproject.contains("pytest") {
            found = true;
            found_test_gate = true;
            let command = toml_basic_string(PYTEST_SAFE_COMMAND);
            let _ = write!(
                gates,
                "\n[[gate]]\nname = \"pytest\"\ncommand = \"{command}\"\ncost = 2\ntimeout_seconds = 900\ntriggers = [\"**/*.py\", \"pyproject.toml\"]\n",
            );
        }
    }
    if !found_test_gate && makefile_has_test_target(main_root) {
        found = true;
        gates.push_str(
            "\n[[gate]]\nname = \"make-test\"\ncommand = \"make test\"\ncost = 2\ntimeout_seconds = 900\ntriggers = [\"**\"]\n",
        );
    }

    if !found {
        return None;
    }
    Some(gates)
}

fn toml_basic_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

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

fn prepare_draft_parts(main_root: &Path) -> Option<PrepareDraftParts> {
    let mut runtimes = String::new();
    let mut steps = String::new();
    let mut guidance: Vec<&'static str> = Vec::new();
    let mut worktree_volume_shared_cache = false;

    // Node. `npm install` is deliberately not a draft: it rewrites the
    // lockfile, and a tracked lockfile rewrite is a tracked-file mutation
    // that the worktree guard refuses without an explicit lease. `npm ci` is
    // the only reproducible npm install, and it requires a committed lock.
    if main_root.join("package.json").exists() {
        runtimes.push_str("\n[[runtimes]]\nname = \"node\"\ncommand = [\"node\", \"--version\"]\n");
        match node_runner(main_root) {
            NodeRunner::Pnpm => {
                worktree_volume_shared_cache = true;
                steps.push_str(&node_step(
                    r#"["sh", "-c", "pnpm install --frozen-lockfile --store-dir \"$AETHYME_PREPARE_CACHE_DIR/pnpm-store\""]"#,
                    r#"["sh", "-c", "pnpm install --offline --frozen-lockfile --store-dir \"$AETHYME_PREPARE_CACHE_DIR/pnpm-store\""]"#,
                    r#"["package.json", "pnpm-lock.yaml"]"#,
                    "repository_shared",
                    "pnpm can share package content through hard links when the store and \
                     worktrees use the same filesystem and the installation mode permits it. \
                     The generated step uses a broker-managed store on the selected worktree \
                     filesystem; node_modules remains a per-worktree output. \
                     `repository_shared` alone does not guarantee deduplication. \
                     pnpm's dev server accepts an ephemeral port with --port 0 and prints \
                     the bound one; prefer that over a fixed PORT in a gate.",
                ));
            }
            NodeRunner::Yarn => {
                steps.push_str(&node_step(
                    r#"["yarn", "install", "--frozen-lockfile"]"#,
                    r#"["yarn", "install", "--offline", "--frozen-lockfile"]"#,
                    r#"["package.json", "yarn.lock"]"#,
                    "worktree_local",
                    "Yarn Berry spells the same guarantee --immutable; adjust if this repo uses it.",
                ));
            }
            NodeRunner::Npm if main_root.join("package-lock.json").exists() => {
                steps.push_str(&node_step(
                    r#"["npm", "ci"]"#,
                    r#"["npm", "ci", "--offline"]"#,
                    r#"["package.json", "package-lock.json"]"#,
                    "worktree_local",
                    "npm installs packages into each worktree. A shared download cache does \
                     not remove those copies. pnpm can share package content when its store \
                     and worktrees use the same filesystem and its installation mode permits \
                     hard links; repository_shared alone does not guarantee deduplication.",
                ));
            }
            NodeRunner::Npm => guidance.push(
                "npm: no package-lock.json found, so no step was drafted. `npm install` \
                 rewrites the lockfile, which is a tracked-file mutation the worktree guard \
                 refuses. Commit package-lock.json and re-run the draft, or adopt pnpm.",
            ),
        }
    }

    // uv. `uv sync` writes a project `.venv/` in-tree, so the output is
    // checkable. Poetry is excluded on purpose: it places the environment in a
    // platform-specific cache path unless `virtualenvs.in-project` is set, so
    // declaring `.venv/` as its output would report `failed` forever.
    if main_root.join("uv.lock").exists() {
        if main_root.join("pyproject.toml").exists() {
            runtimes.push_str("\n[[runtimes]]\nname = \"uv\"\ncommand = [\"uv\", \"--version\"]\n");
            steps.push_str(
                "\n[[steps]]\n\
                 # uv writes a project-local .venv/. To download each artifact once\n\
                 # across worktrees, set cache = \"repository_shared\" and pass the\n\
                 # exported store: [\"sh\", \"-c\", \"uv sync --frozen --cache-dir \\\"$AETHYME_PREPARE_CACHE_DIR\\\"\"].\n\
                 name = \"python-dependencies\"\n\
                 command = [\"uv\", \"sync\", \"--frozen\"]\n\
                 offline_command = [\"uv\", \"sync\", \"--frozen\", \"--offline\"]\n\
                 inputs = [\"pyproject.toml\", \"uv.lock\"]\n\
                 outputs = [\".venv/\"]\n\
                 cache = \"worktree_local\"\n\
                 required_for_hooks = true\n",
            );
        } else {
            guidance.push(
                "uv: uv.lock found without a pyproject.toml, so no step was drafted; \
                 `uv sync` needs both.",
            );
        }
    } else if main_root.join("poetry.lock").exists() {
        guidance.push(
            "poetry: no step was drafted. `poetry install` places the environment outside \
             the worktree unless `virtualenvs.in-project` is true, so a declared in-tree \
             output would never appear. Set that option, or migrate to uv.",
        );
    } else if main_root.join("requirements.txt").exists() {
        guidance.push(
            "pip: no step was drafted. Installing into the interpreter writes nothing into \
             the worktree, so there is no output `prepare` can check. Declare the \
             environment explicitly (uv sync) or create a venv with declared outputs.",
        );
    }

    if manifest_exists(main_root, &["Cargo.toml", "rust/Cargo.toml"]) {
        guidance.push(
            "cargo: no step is needed. `cargo fetch` populates the shared ~/.cargo registry \
             and writes nothing into the worktree, so a bare checkout already satisfies \
             its gates. Use a [gate.managed_cache] entry for compiled output instead.",
        );
    }
    if manifest_exists(main_root, &["go.mod"]) {
        guidance.push(
            "go: no step is needed. `go mod download` populates the shared module cache and \
             writes nothing into the worktree, so a bare checkout already satisfies its \
             gates.",
        );
    }

    if steps.is_empty() && guidance.is_empty() {
        return None;
    }
    Some(PrepareDraftParts {
        runtimes,
        steps,
        guidance: guidance.into_iter().map(str::to_string).collect(),
        worktree_volume_shared_cache,
    })
}

/// The draftable `.aethyme/prepare.toml`, or `None` when this repository has
/// no step worth declaring.
///
/// The draft is parsed by the real configuration reader before it is returned,
/// so `init` cannot emit a file that `prepare` would reject. The reader is the
/// only authority on what is valid; this module only decides what is worth
/// declaring. See [`prepare_guidance`] for the explanation when no step is
/// emitted but the repository was recognized.
pub fn draft_prepare_config(main_root: &Path) -> Option<String> {
    let parts = prepare_draft_parts(main_root)?;
    // No steps means no writable configuration: the reader rejects an empty
    // step list, so a guidance-only repository gets a check detail instead of
    // a file it could never use.
    if parts.steps.is_empty() {
        return None;
    }

    let mut draft = String::from(
        "# Draft generated by `aethyme init` from this repo's manifests.\n\
         # REVIEW EVERY STEP: commands, inputs, outputs, and cache policy are guesses.\n\
         #\n\
         # A step is only valid when its command deterministically creates every\n\
         # declared output — `prepare` records `failed` for outputs that never appear.\n\
         #\n\
         # cache = \"worktree_local\"    each worktree installs its own copy.\n\
         # cache = \"repository_shared\" exports AETHYME_PREPARE_CACHE_DIR and serializes\n\
         #                            writers through broker state. The command must use\n\
         #                            that path as its package-manager store. Its root can\n\
         #                            be on the host filesystem or selected worktree volume;\n\
         #                            this pnpm draft selects the latter for same-filesystem\n\
         #                            package imports. Worktree outputs can still allocate a\n\
         #                            separate copy per session.\n\
         #                            Sharing a cache is not a storage quota.\n\
         #\n\
         # The store is keyed by preparation digest, so a repository whose lockfile\n\
         # changes between branches grows one directory per distinct input set. max_bytes\n\
         # defaults to 8 GiB and is a pre-run rotation threshold, not a write quota: a\n\
         # running install can exceed it, and worktree outputs are separate.\n\
         #\n\
         # Nesting: this draft reads the repository root only. A manifest in a\n\
         # subdirectory needs its own step with repository-relative paths.\n\
         \n\
         schema_version = 1\n",
    );
    draft.push_str(&parts.runtimes);
    draft.push_str(&parts.steps);
    for note in &parts.guidance {
        draft.push('\n');
        draft.push_str("# ");
        draft.push_str(note);
        draft.push('\n');
    }
    if parts.worktree_volume_shared_cache {
        draft.push_str("\n[shared_cache]\nroot = \"worktree_volume\"\n");
    }

    if crate::preparation::parse_config(&draft).is_err() {
        return None;
    }
    Some(draft)
}

/// Why no step was drafted, for a repository that was recognized but needs no
/// per-worktree install.
///
/// Without this the reasoning is lost: a Rust or Go customer is told only
/// that nothing was written, and cannot tell "correct, nothing to do" from
/// "the detector did not understand my repository".
pub fn prepare_guidance(main_root: &Path) -> Vec<String> {
    prepare_draft_parts(main_root)
        .map(|parts| parts.guidance)
        .unwrap_or_default()
}

/// One Node preparation step. The cache note is emitted as a comment so the
/// shared-store trade-off is visible at the point a customer chooses a policy.
fn node_step(
    command: &str,
    offline_command: &str,
    inputs: &str,
    cache: &str,
    cache_note: &str,
) -> String {
    format!(
        "\n[[steps]]\n\
         # {cache_note}\n\
         name = \"javascript-dependencies\"\n\
         command = {command}\n\
         offline_command = {offline_command}\n\
         inputs = {inputs}\n\
         outputs = [\"node_modules/\"]\n\
         cache = \"{cache}\"\n\
         required_for_hooks = true\n"
    )
}

/// Whether any ecosystem manifest exists at the repository root.
///
/// Distinguishes "this repository needs no per-worktree install" (Cargo, Go)
/// from "this repository's dependencies are unknown" (nothing recognized).
/// The first is a pass; the second is a warning worth a human's attention.
fn detects_any_manifest(main_root: &Path) -> bool {
    manifest_exists(
        main_root,
        &[
            "package.json",
            "Cargo.toml",
            "rust/Cargo.toml",
            "go.mod",
            "pyproject.toml",
            "requirements.txt",
            "uv.lock",
            "poetry.lock",
        ],
    )
}

/// Adaptive preparation drafting: sniff the repo's manifests and write a
/// draft `.aethyme/prepare.toml`. Never overwrites, exactly like
/// [`draft_gates`]. NOT scaffolding, NOT certification — the output depends
/// on the repo.
pub fn draft_prepare(repo_hint: &Path) -> Result<InitReport, BrokerOpError> {
    let repo = crate::GitRepo::discover(repo_hint).map_err(BrokerOpError::Git)?;
    let checkout_root = repo.root();
    let check = match draft_prepare_config(checkout_root) {
        Some(draft) => ensure_file(
            &checkout_root.join(".aethyme/prepare.toml"),
            "prepare.draft",
            || draft,
        ),
        None if aethyme_config::config_exists(
            &checkout_root.join(aethyme_config::CONFIG_DIR),
            "prepare",
        ) =>
        {
            Check {
                id: "prepare.draft",
                status: CheckStatus::Pass,
                detail: ".aethyme/prepare.toml present (never overwritten)".into(),
            }
        }
        None if detects_any_manifest(checkout_root) => {
            let guidance = prepare_guidance(checkout_root);
            Check {
                id: "prepare.draft",
                status: CheckStatus::Pass,
                detail: if guidance.is_empty() {
                    "no per-worktree dependency tree — this repository's dependencies are \
                     already host-global, so a bare worktree satisfies its gates"
                        .into()
                } else {
                    format!("no step drafted — {}", guidance.join(" "))
                },
            }
        }
        None => Check {
            id: "prepare.draft",
            status: CheckStatus::Warn,
            detail: "no dependency manifest recognized at the repository root; declare \
                     .aethyme/prepare.toml yourself if this project installs anything \
                     into the worktree"
                .into(),
        },
    };
    Ok(InitReport {
        check_mode: false,
        checks: vec![check],
    })
}

fn manifest_exists(main_root: &Path, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| main_root.join(c).exists())
}

fn package_json_scripts(main_root: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(main_root.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut scripts: Vec<String> = value.get("scripts")?.as_object()?.keys().cloned().collect();
    scripts.sort();
    Some(scripts)
}

#[derive(Clone, Copy)]
enum NodeRunner {
    Pnpm,
    Yarn,
    Npm,
}

fn node_runner(main_root: &Path) -> NodeRunner {
    if main_root.join("pnpm-lock.yaml").exists() {
        NodeRunner::Pnpm
    } else if main_root.join("yarn.lock").exists() {
        NodeRunner::Yarn
    } else {
        NodeRunner::Npm
    }
}

fn node_script_command(main_root: &Path, script: &str) -> String {
    match (node_runner(main_root), script) {
        (NodeRunner::Pnpm, _) => format!("pnpm {script}"),
        (NodeRunner::Yarn, _) => format!("yarn {script}"),
        (NodeRunner::Npm, "test") => "npm test --silent".into(),
        (NodeRunner::Npm, _) => format!("npm run {script} --silent"),
    }
}

fn makefile_has_test_target(main_root: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(main_root.join("Makefile")) else {
        return false;
    };
    text.lines().any(|line| {
        if line.starts_with('\t') {
            return false;
        }
        let line = line.trim_start();
        !line.starts_with('#') && line.starts_with("test:")
    })
}

// ── document / control helpers ───────────────────────────────────────

fn protocol_status(main_root: &Path) -> CheckStatus {
    let has_protocol = ["AGENTS.md", "CLAUDE.md"].iter().any(|name| {
        std::fs::read_to_string(main_root.join(name))
            .map(|text| text.contains("Broker Coordination"))
            .unwrap_or(false)
    });
    let local_protocol = main_root.join(".aethyme/local/enabled").is_file()
        && std::fs::read_to_string(main_root.join(".aethyme/local/AGENTS.md"))
            .map(|text| text.contains("Broker Coordination"))
            .unwrap_or(false);
    if has_protocol || local_protocol {
        CheckStatus::Pass
    } else if broker_is_configured(main_root) {
        CheckStatus::Fail
    } else {
        CheckStatus::Skipped
    }
}

fn broker_is_configured(main_root: &Path) -> bool {
    let dir = main_root.join(aethyme_config::CONFIG_DIR);
    ["config", "gates"]
        .iter()
        .any(|stem| !matches!(aethyme_config::resolve_config_path(&dir, stem), Ok(None)))
}

fn protocol_detail(main_root: &Path) -> String {
    if protocol_status(main_root) == CheckStatus::Pass {
        if main_root.join(".aethyme/local/enabled").is_file() {
            "local agent protocol active through .aethyme/local/AGENTS.md".into()
        } else {
            "agent protocol present in AGENTS.md/CLAUDE.md".into()
        }
    } else if broker_is_configured(main_root) {
        "configured repository is missing the generated Broker Coordination policy — \
         run `aethyme deploy --repo .`; agents will not follow the loop without it"
            .into()
    } else {
        "repository is not deployed — run `aethyme deploy --repo .` to initialize \
         broker state and install mandatory agent policy"
            .into()
    }
}

fn validate_gates(main_root: &Path) -> Check {
    match crate::gates::load_gates(main_root) {
        Ok(gates) => match aethyme_config::resolve_config_path(
            &main_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) {
            Ok(Some(path)) => {
                let Some(name) = path.file_name() else {
                    return Check {
                        id: "certify.gates",
                        status: CheckStatus::Fail,
                        detail: "cannot determine the resolved gates configuration path".into(),
                    };
                };
                let relpath = format!(
                    "{}/{name}",
                    aethyme_config::CONFIG_DIR,
                    name = name.to_string_lossy()
                );
                match crate::GitRepo::discover(main_root)
                    .and_then(|repository| repository.is_tracked(&relpath))
                {
                    Ok(true) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Pass,
                        detail: format!("gates.toml valid — {} gate(s), cheap-first", gates.len()),
                    },
                    Ok(false) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Warn,
                        detail: format!(
                            "gates.toml valid — {} gate(s), but .aethyme/gates.toml is untracked and will be absent from spawned worktrees and submitted trees; review and commit it",
                            gates.len()
                        ),
                    },
                    Err(error) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Fail,
                        detail: format!("cannot determine whether gates.toml is tracked: {error}"),
                    },
                }
            }
            Ok(None) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: "gates configuration disappeared during validation".into(),
            },
            Err(error) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: format!("cannot resolve gates configuration for tracking check: {error}"),
            },
        },
        Err(crate::gates::GateConfigError::Missing(_)) => Check {
            id: "certify.gates",
            status: CheckStatus::Warn,
            detail: "no gates.toml — broker runs in conflict-only mode (no verification)".into(),
        },
        Err(err) => Check {
            id: "certify.gates",
            status: CheckStatus::Fail,
            detail: format!("gates.toml invalid: {err}"),
        },
    }
}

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
