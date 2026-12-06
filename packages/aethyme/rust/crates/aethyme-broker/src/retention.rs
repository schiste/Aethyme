//! Repository-declared broker retention policy.
//!
//! Missing configuration is intentional: conservative shipped defaults keep
//! normal repositories bounded without making enrollment depend on another
//! generated file. Maintainers may override the policy in
//! `.aethyme/broker.toml`.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub const BROKER_CONFIG_RELPATH: &str = ".aethyme/broker.toml";
pub const RETENTION_POLICY_SCHEMA_VERSION: u32 = 1;
pub(crate) const MIN_RECOVERY_ARCHIVE_RETENTION_MS: u64 = 15 * 24 * 60 * 60 * 1_000;

const RETENTION_POLICY_FIELDS: &[&str] = &[
    "schema_version",
    "terminal_events_days",
    "gate_results_days",
    "terminal_merge_queue_days",
    "command_metrics_days",
    "closed_worktrees_days",
    "closed_worktree_grace_hours",
    "auto_cleanup_worktrees_on_finish",
    "compact_closed_worktrees",
    "publication_exposure_days",
    "retained_bytes_budget",
    "artifact_reclaim_days",
    "orphan_worktree_roots_days",
    "session_abandoned_after_hours",
    "session_landed_after_hours",
    "session_merged_after_hours",
    "session_no_work_abandoned_after_hours",
    "expire_abandoned_task_leases",
    "idle_session_artifact_hours",
    "artifact_sweep_budget_ms",
    "artifact_sweep_headroom_bytes",
    "artifact_sweep_interval_hours",
    "artefact_directories",
    "startup_budget_ms",
    "routine_size_budget_ms",
    "size_record_ttl_hours",
    "recovery_archive_days",
    "gate_cache_bytes_budget",
];

/// Directory names that are repository source or control roots rather than
/// regenerable build output. Configured artefact names use a deliberately
/// broad non-empty-directory witness, so allowing these names would let a
/// typo turn normal repository content into a deletion candidate.
///
/// Two groups, and the second carries the larger loss. Source and tooling roots
/// (`src`, `lib`, `tests`, `docs`) are tracked, so removing one costs a
/// checkout. Data roots (`data`, `fixtures`, `logs`, `coverage`) are usually
/// ignored, and being ignored is exactly what makes them grow large enough to
/// tempt an operator into listing them -- and unrecoverable once removed. That
/// is the case the built-in catalog's fixed list was written to refuse:
/// "large and ignored" also matches a downloaded dataset or a local database
/// someone cannot rebuild.
const PROTECTED_ARTEFACT_DIRECTORY_NAMES: &[&str] = &[
    ".aethyme", ".git", ".github", ".gitlab", ".idea", ".vscode", "coverage", "data", "doc",
    "docs", "example", "examples", "fixtures", "include", "lib", "logs", "src", "test", "tests",
];

pub(crate) fn is_safe_artefact_directory_name(name: &str) -> bool {
    !PROTECTED_ARTEFACT_DIRECTORY_NAMES
        .iter()
        .any(|protected| name.eq_ignore_ascii_case(protected))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionPolicy {
    pub schema_version: u32,
    pub terminal_events_days: u32,
    pub gate_results_days: u32,
    pub terminal_merge_queue_days: u32,
    pub command_metrics_days: u32,
    /// Days an unverified promoted publication may remain outstanding before
    /// it becomes an explicit terminal expiry rather than an eternal blocker.
    pub publication_exposure_days: u32,
    /// Soft repository storage budget. `0` disables budget warnings.
    pub retained_bytes_budget: u64,
    /// Idle days before a closed session's unproven worktree is eligible for
    /// GC. Worktrees with representation proof are eligible regardless of age;
    /// build caches use `artifact_reclaim_days` instead. This does not affect
    /// committed work or authorize removal without provenance proof.
    pub closed_worktrees_days: u32,
    /// Hours a state-only closed session's worktree is kept before `gc plan`
    /// may propose removing it, even when it is clean and its work has
    /// landed. `finish close` keeps the checkout on purpose, and an agent
    /// that closed one a minute ago may still be about to look at it. `0`
    /// means no grace period; like every worktree proposal, this never
    /// authorizes removing a dirty or unrepresented checkout.
    pub closed_worktree_grace_hours: u32,
    /// Automatically remove safe, broker-owned worktrees when `finish` closes
    /// a session. Set false to retain them for inspection or reuse; manual
    /// cleanup remains available, and unsafe or unproven work is never removed.
    pub auto_cleanup_worktrees_on_finish: bool,
    /// When enabled, the automatic cleaner may replace a full, safely owned
    /// closed checkout with a verified compact recovery archive before the
    /// ordinary checkout grace expires. The archive carries its own immutable
    /// minimum retention floor; this is off by default.
    pub compact_closed_worktrees: bool,
    /// Idle days before a closed session's build caches are reclaimed without
    /// confirmation. This does not affect committed work or the worktree
    /// itself; a maintainer may raise it to trade disk space for faster reuse.
    pub artifact_reclaim_days: u32,
    pub orphan_worktree_roots_days: u32,
    /// Hours a session may go without any evidence of a working agent
    /// before the broker concludes the agent is gone and stops letting
    /// the session pin its worktree and branch. `0` disables the lane and
    /// restores the previous unbounded hold.
    ///
    /// This only makes a worktree a cleanup *candidate*. Dirty trees,
    /// unpromoted commits, and unproven provenance still block removal, so
    /// raising this trades disk against how long a dead session's disk is
    /// held -- never against whether committed work survives.
    pub session_abandoned_after_hours: u32,
    /// Hours of inactivity before a clean, recorded-as-landed session with
    /// a proven-gone holder can enter the normal guarded retirement path.
    /// Zero disables early landed-session retirement.
    pub session_landed_after_hours: u32,
    /// Hours of inactivity, counted from the later of the session's last
    /// activity and the merge of its last pull request, before a spawned
    /// session whose every recorded pull request is merged, whose HEAD is
    /// proven landed on the fetched default branch and whose checkout is clean
    /// is closed automatically, as `finish` would close it. It shortens
    /// `session_landed_after_hours` for that case only and keeps every one of
    /// its proofs, and additionally requires that no gate, queue entry,
    /// operation, preparation or artifact producer of the session is running.
    /// Zero disables this earlier path.
    pub session_merged_after_hours: u32,
    /// Hours of inactivity before a session that never did any work closes,
    /// instead of `session_abandoned_after_hours`: its branch HEAD is still
    /// its diff base, its checkout holds no uncommitted or untracked
    /// non-ignored content, its recorded holder is gone past the lease stale
    /// grace, and it holds no explicit claim, unresolved operation, running
    /// preparation, merge-queue entry or open pull request. A session with no
    /// recorded holder keeps the full window. Never longer than the main
    /// window; `0` disables this earlier path, as does
    /// `session_abandoned_after_hours = 0`.
    pub session_no_work_abandoned_after_hours: u32,
    /// Opt in to guarded expiry of versioned task ownership after upgrading
    /// and draining older clients. Legacy or unknown holder evidence remains
    /// protected. This changes metadata eligibility, never deletion proofs.
    pub expire_abandoned_task_leases: bool,
    /// Legacy configuration field retained so older `.aethyme/broker.toml`
    /// files continue to parse. Autonomous sweeps always preserve caches from
    /// open sessions because quiet-agent time and shallow directory timestamps
    /// cannot prove that a deep build output tree is unused.
    pub idle_session_artifact_hours: u32,
    /// Wall-clock budget for the autonomous artifact sweep. `0` disables it.
    pub artifact_sweep_budget_ms: u64,
    /// Proactive free-space reserve for bounded cache maintenance, sampled
    /// independently on discovered placement and cache volumes. Foreground
    /// sampling is bounded; detached continuation includes recorded session roots.
    /// This is a scheduling signal,
    /// never authority to delete active or unproven data. Values below gate
    /// headroom retain that existing safety threshold.
    pub artifact_sweep_headroom_bytes: u64,
    /// Minimum spacing between autonomous artifact sweeps.
    pub artifact_sweep_interval_hours: u32,
    /// Additional single-component directory names that may be treated as
    /// regenerable artifacts. This is additive to the built-in catalog; an
    /// operator cannot use configuration to weaken a built-in witness.
    pub artefact_directories: Vec<String>,
    pub startup_budget_ms: u64,
    /// Wall-clock budget a *routine* check -- `broker status`, `doctor` --
    /// may spend measuring one directory it has never sized. `0` disables
    /// warming -- no walk clears a deadline that has already passed -- leaving
    /// routine totals frozen at whatever `gc plan` last recorded.
    ///
    /// This is not a budget for sizing everything. Routine checks read
    /// recorded sizes and walk nothing; this buys exactly one measurement per
    /// pass so a machine nobody audits still converges on knowing its own
    /// size. The ceiling is deliberately small: a routine check that can
    /// afford the whole walk has become the expensive walk again (#176).
    pub routine_size_budget_ms: u64,
    /// How long a recorded directory size is treated as current. Past this, a
    /// routine check prefers to spend its measurement budget refreshing it.
    pub size_record_ttl_hours: u32,
    /// Days a recovery archive written by `finish cleanup resolve --archive`
    /// is kept before `gc plan` proposes it. `0` keeps every archive.
    ///
    /// Archives hold work that exists nowhere else by construction, so this
    /// only ever makes one a *reviewed* candidate: nothing removes an archive
    /// without an operator confirming the plan that names it. An archive
    /// whose commits have since landed and that holds no uncommitted changes
    /// is proposed before this age, because nothing in it is unique any more.
    pub recovery_archive_days: u32,
    /// Bytes of *older* gate cache entries `gc plan` leaves in place (#295).
    /// The most recently used entry of each kind and every entry a running
    /// gate holds are kept outside this budget. Older idle entries are kept
    /// most-recently-used first until the next would exceed it; that entry and
    /// every older one are proposed. `0` proposes every older idle entry.
    pub gate_cache_bytes_budget: u64,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            schema_version: RETENTION_POLICY_SCHEMA_VERSION,
            terminal_events_days: 180,
            gate_results_days: 30,
            terminal_merge_queue_days: 180,
            command_metrics_days: 30,
            closed_worktrees_days: 7,
            closed_worktree_grace_hours: 24,
            auto_cleanup_worktrees_on_finish: true,
            compact_closed_worktrees: false,
            publication_exposure_days: 30,
            retained_bytes_budget: 1_073_741_824,
            artifact_reclaim_days: 0,
            orphan_worktree_roots_days: 1,
            session_abandoned_after_hours: 24,
            session_landed_after_hours: 4,
            session_merged_after_hours: 2,
            session_no_work_abandoned_after_hours: 4,
            expire_abandoned_task_leases: false,
            idle_session_artifact_hours: 24,
            artifact_sweep_budget_ms: 5_000,
            artifact_sweep_headroom_bytes: 16 * 1024 * 1024 * 1024,
            artifact_sweep_interval_hours: 24,
            artefact_directories: Vec::new(),
            startup_budget_ms: 25,
            routine_size_budget_ms: 200,
            size_record_ttl_hours: 24,
            recovery_archive_days: 90,
            // Half the free space a gate demands before it starts. One warm
            // cargo target for this workspace is 2-8 GiB, so the budget keeps
            // a typical cache warm while an overgrown one -- the 7.7 GiB entry
            // behind #295 -- is proposed rather than silently retained.
            gate_cache_bytes_budget: crate::DEFAULT_GATE_HEADROOM_BYTES / 2,
        }
    }
}

impl RetentionPolicy {
    /// The no-work window in milliseconds: never longer than the abandonment
    /// window, and `0` (disabled) when either is zero.
    pub(crate) fn no_work_abandonment_window_ms(&self) -> i64 {
        if self.session_abandoned_after_hours == 0 {
            return 0;
        }
        i64::from(
            self.session_no_work_abandoned_after_hours
                .min(self.session_abandoned_after_hours),
        )
        .saturating_mul(3_600_000)
    }

    /// State-only close retains a checkout for inspection. Both reviewed GC
    /// and unattended removal must honor that same window; explicit cleanup
    /// remains an operator decision. Missing close times use the row update
    /// time, and future timestamps conservatively remain within the window.
    /// Compact archives preserve recovery for at least 15 days and never
    /// for less than the configured full-checkout grace. The duration is
    /// copied into each archive so a later policy reduction cannot shorten
    /// already-promised recovery.
    pub(crate) fn compact_archive_minimum_retention_ms(&self) -> u64 {
        MIN_RECOVERY_ARCHIVE_RETENTION_MS
            .max(u64::from(self.closed_worktree_grace_hours).saturating_mul(60 * 60 * 1_000))
    }

    pub(crate) fn closed_worktree_in_grace(
        &self,
        session: &crate::Session,
        evaluated_at_ms: i64,
    ) -> bool {
        self.closed_worktree_grace_hours > 0
            && session.cleanup_state == crate::SessionCleanupState::Closed
            && session.cleanup_completed_at.is_none()
            && evaluated_at_ms.saturating_sub(session.closed_at.unwrap_or(session.updated_at))
                < i64::from(self.closed_worktree_grace_hours).saturating_mul(3_600_000)
    }

    pub fn validate(&self) -> Result<(), RetentionConfigError> {
        if self.schema_version != RETENTION_POLICY_SCHEMA_VERSION {
            return Err(RetentionConfigError::UnsupportedSchema {
                found: self.schema_version,
                supported: RETENTION_POLICY_SCHEMA_VERSION,
            });
        }
        for (field, value) in [
            ("terminal_events_days", self.terminal_events_days),
            ("gate_results_days", self.gate_results_days),
            ("terminal_merge_queue_days", self.terminal_merge_queue_days),
            ("command_metrics_days", self.command_metrics_days),
            ("closed_worktrees_days", self.closed_worktrees_days),
            ("publication_exposure_days", self.publication_exposure_days),
        ] {
            if value == 0 || value > 36_500 {
                return Err(RetentionConfigError::InvalidValue {
                    field,
                    value: value.to_string(),
                    constraint: "must be between 1 and 36500 days",
                });
            }
        }
        if self.retained_bytes_budget > 1_125_899_906_842_624 {
            return Err(RetentionConfigError::InvalidValue {
                field: "retained_bytes_budget",
                value: self.retained_bytes_budget.to_string(),
                constraint: "must be between 0 (warnings disabled) and 1 PiB",
            });
        }
        // These two accept 0, meaning no grace period. Neither removes
        // committed work, so waiting is a convenience rather than a safeguard.
        for (field, value) in [
            ("artifact_reclaim_days", self.artifact_reclaim_days),
            (
                "orphan_worktree_roots_days",
                self.orphan_worktree_roots_days,
            ),
        ] {
            if value > 36_500 {
                return Err(RetentionConfigError::InvalidValue {
                    field,
                    value: value.to_string(),
                    constraint: "must be between 0 (no grace period) and 36500 days",
                });
            }
        }
        if self.recovery_archive_days > 36_500 {
            return Err(RetentionConfigError::InvalidValue {
                field: "recovery_archive_days",
                value: self.recovery_archive_days.to_string(),
                constraint: "must be between 0 (keep every archive) and 36500 days",
            });
        }
        // 0 disables the lane. The ceiling is a year: a longer window is
        // indistinguishable from the unbounded hold this field exists to
        // end, and is almost certainly a units mistake.
        if self.session_abandoned_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_abandoned_after_hours",
                value: self.session_abandoned_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_landed_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_landed_after_hours",
                value: self.session_landed_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_no_work_abandoned_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_no_work_abandoned_after_hours",
                value: self.session_no_work_abandoned_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_merged_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_merged_after_hours",
                value: self.session_merged_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.idle_session_artifact_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "idle_session_artifact_hours",
                value: self.idle_session_artifact_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.closed_worktree_grace_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "closed_worktree_grace_hours",
                value: self.closed_worktree_grace_hours.to_string(),
                constraint: "must be between 0 (no grace period) and 8760 hours",
            });
        }
        if self.artifact_sweep_budget_ms > 60_000 {
            return Err(RetentionConfigError::InvalidValue {
                field: "artifact_sweep_budget_ms",
                value: self.artifact_sweep_budget_ms.to_string(),
                constraint: "must be between 0 (disabled) and 60000 milliseconds",
            });
        }
        if !(1..=8_760).contains(&self.artifact_sweep_interval_hours) {
            return Err(RetentionConfigError::InvalidValue {
                field: "artifact_sweep_interval_hours",
                value: self.artifact_sweep_interval_hours.to_string(),
                constraint: "must be between 1 and 8760 hours",
            });
        }
        for directory in &self.artefact_directories {
            let mut components = Path::new(directory).components();
            let valid = !directory.is_empty()
                && !directory.contains('/')
                && !directory.contains('\\')
                && !directory.contains('\0')
                && matches!(components.next(), Some(std::path::Component::Normal(_)))
                && components.next().is_none();
            if !valid || !is_safe_artefact_directory_name(directory) {
                return Err(RetentionConfigError::InvalidValue {
                    field: "artefact_directories",
                    value: directory.clone(),
                    constraint: "each entry must be one non-empty safe directory name without path separators or reserved source/control names",
                });
            }
        }
        // A routine check may spend at most a quarter second measuring. Any
        // larger and the split this bounds -- routine check against expensive
        // walk -- stops being a split.
        if self.routine_size_budget_ms > 250 {
            return Err(RetentionConfigError::InvalidValue {
                field: "routine_size_budget_ms",
                value: self.routine_size_budget_ms.to_string(),
                constraint: "must be between 0 (no warming) and 250 milliseconds",
            });
        }
        if !(1..=8_760).contains(&self.size_record_ttl_hours) {
            return Err(RetentionConfigError::InvalidValue {
                field: "size_record_ttl_hours",
                value: self.size_record_ttl_hours.to_string(),
                constraint: "must be between 1 and 8760 hours",
            });
        }
        if self.gate_cache_bytes_budget > 1_125_899_906_842_624 {
            return Err(RetentionConfigError::InvalidValue {
                field: "gate_cache_bytes_budget",
                value: self.gate_cache_bytes_budget.to_string(),
                constraint: "must be between 0 (keep nothing idle) and 1 PiB",
            });
        }
        if !(1..=5_000).contains(&self.startup_budget_ms) {
            return Err(RetentionConfigError::InvalidValue {
                field: "startup_budget_ms",
                value: self.startup_budget_ms.to_string(),
                constraint: "must be between 1 and 5000 milliseconds",
            });
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RetentionConfigError {
    #[error("cannot read broker retention config at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("broker.toml: {0}")]
    Parse(String),
    #[error("unsupported retention policy schema {found}; this binary supports schema {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("retention.{field}={value} is invalid: {constraint}")]
    InvalidValue {
        field: &'static str,
        value: String,
        constraint: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RetentionConfigWarning {
    /// The dotted configuration key that was ignored.
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for RetentionConfigWarning {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.field, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RetentionPolicyLoadReport {
    pub policy: RetentionPolicy,
    pub warnings: Vec<RetentionConfigWarning>,
}

fn unknown_retention_field_warning(field: String, schema_version: u32) -> RetentionConfigWarning {
    RetentionConfigWarning {
        message: format!(
            "unknown field `{field}` for retention schema {schema_version}; ignored so known retention settings remain active; check its spelling or upgrade Aethyme if intentional"
        ),
        field,
    }
}

fn unknown_broker_field_warning(field: String) -> RetentionConfigWarning {
    RetentionConfigWarning {
        message: format!(
            "unknown broker configuration field `{field}`; ignored so known broker settings remain active; check its spelling or upgrade Aethyme if intentional"
        ),
        field,
    }
}

/// Read the version marker before deserializing the policy's field set.
///
/// The version is the compatibility boundary: an older binary can safely
/// ignore a field it does not know while still applying the fields it does
/// know, but it must refuse a schema whose semantics it cannot interpret.
pub fn load_retention_policy_report(
    repo: &Path,
) -> Result<RetentionPolicyLoadReport, RetentionConfigError> {
    // `.aethyme/broker.toml`, `.yaml` or `.yml` (#1223), as TOML text.
    let text =
        match aethyme_config::read_config_toml(&repo.join(aethyme_config::CONFIG_DIR), "broker") {
            Ok(Some((_, text))) => text,
            Ok(None) => {
                return Ok(RetentionPolicyLoadReport {
                    policy: RetentionPolicy::default(),
                    warnings: Vec::new(),
                });
            }
            Err(error) => return Err(RetentionConfigError::Parse(error.to_string())),
        };

    let root: toml::Value = toml::from_str(&text)
        .map_err(|error: toml::de::Error| RetentionConfigError::Parse(error.to_string()))?;
    let root = root.as_table().ok_or_else(|| {
        RetentionConfigError::Parse("the document root must be a TOML table".into())
    })?;
    let mut warnings = Vec::new();
    for field in root.keys().filter(|field| field.as_str() != "retention") {
        warnings.push(unknown_broker_field_warning(format!("broker.{field}")));
    }

    let retention = match root.get("retention") {
        None => toml::map::Map::new(),
        Some(toml::Value::Table(retention)) => retention.clone(),
        Some(_) => {
            return Err(RetentionConfigError::Parse(
                "the `retention` value must be a TOML table".into(),
            ));
        }
    };
    let schema_version = match retention.get("schema_version") {
        None => RETENTION_POLICY_SCHEMA_VERSION,
        Some(toml::Value::Integer(value)) if (0..=i64::from(u32::MAX)).contains(value) => {
            *value as u32
        }
        Some(_) => {
            return Err(RetentionConfigError::Parse(
                "retention.schema_version must be an unsigned integer".into(),
            ));
        }
    };
    if schema_version != RETENTION_POLICY_SCHEMA_VERSION {
        return Err(RetentionConfigError::UnsupportedSchema {
            found: schema_version,
            supported: RETENTION_POLICY_SCHEMA_VERSION,
        });
    }

    let mut known_fields = toml::map::Map::new();
    for (field, value) in retention {
        if RETENTION_POLICY_FIELDS.contains(&field.as_str()) {
            known_fields.insert(field, value);
        } else {
            warnings.push(unknown_retention_field_warning(
                format!("retention.{field}"),
                schema_version,
            ));
        }
    }
    warnings.sort_by(|left, right| left.field.cmp(&right.field));

    let policy: RetentionPolicy = toml::Value::Table(known_fields)
        .try_into()
        .map_err(|error: toml::de::Error| RetentionConfigError::Parse(error.to_string()))?;
    policy.validate()?;
    Ok(RetentionPolicyLoadReport { policy, warnings })
}

pub fn load_retention_policy(repo: &Path) -> Result<RetentionPolicy, RetentionConfigError> {
    Ok(load_retention_policy_report(repo)?.policy)
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GcRowKind {
    Event,
    GateResult,
    Advisory,
    EntryExposure,
    IntegrationReconciliationEntry,
    MergeQueue,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRowCandidate {
    pub kind: GcRowKind,
    pub id: i64,
    pub recorded_at: i64,
    pub estimated_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_log_path: Option<String>,
    /// SHA-256 of the complete reviewed SQLite row, including column names
    /// and typed values. Older journals omit this field; a present row then
    /// fails closed during replay, while an absent row remains idempotent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GcFileAction {
    Delete,
    Rewrite,
}

/// The only file a GC plan ever rewrites rather than deletes.
pub(crate) const COMMAND_METRICS_LOG: &str = ".aethyme/logs/command-metrics.jsonl";

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcFileCandidate {
    pub path: String,
    pub action: GcFileAction,
    pub before_sha256: String,
    pub after_sha256: Option<String>,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub source_row_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcWorktreeCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    pub worktree_present: bool,
    pub branch_ref: String,
    pub branch_tip: Option<String>,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub closed_at: i64,
}

/// A git-ignored build directory inside a retained worktree.
///
/// Reclaiming these is provenance-neutral: they hold no committed work, so
/// they are recoverable by rebuilding and are considered independently of the
/// worktree's own cleanup disposition.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcArtifactCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    /// Path of the build directory relative to the worktree root.
    pub relative_dir: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub idle_days: u32,
}

/// One entry of this repository's managed gate cache that a reviewed
/// `gc apply` may remove (#295).
///
/// Every field is part of the authorization digest, sizes and last use
/// included: a gate that ran between plan and apply changes them, and an
/// operator who approved removing an idle cache has not approved removing one
/// that just became warm again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheCandidate {
    /// Directory name under the repository's gate cache root.
    pub entry: String,
    /// The gate's `managed_cache.key` this directory belongs to; the host
    /// resource lease a running gate holds is named after it.
    pub cache_key: String,
    pub path: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub last_used_at_ms: i64,
    pub age_days: u32,
    pub reason: String,
}

/// Why one gate cache entry is or is not proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GcGateCacheDisposition {
    /// Proposed: least recently used beyond the budget, or an interrupted
    /// rotation whose process is gone.
    Reclaimable,
    /// A running gate, a live gate process, or an unreadable lease registry
    /// may be using it. Never proposed.
    Held,
    /// The most recently used entry of its kind, which the next gate of that
    /// kind reuses. Kept whatever the budget unless the plan was made with
    /// `--include-active-gate-cache`.
    Active,
    /// An older entry recently used enough to fit the budget; kept warm.
    WithinBudget,
    /// Not sized on this pass, so it cannot be ranked against the budget.
    Unmeasured,
}

/// One directory under this repository's gate cache root, proposed or not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheEntry {
    pub entry: String,
    pub cache_key: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_days: Option<u32>,
    pub disposition: GcGateCacheDisposition,
    pub reason: String,
}

/// This repository's managed gate cache, as `gc plan` found it (#295).
///
/// The cache lives under the per-user cache directory, not beside any
/// worktree, which is why no earlier `gc plan` total ever counted it. Only
/// this repository's subdirectory is inventoried: another repository's gate
/// cache belongs to that repository's broker. Reporting only -- the digest
/// covers [`GcPlan::gate_caches`], never this.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheInventory {
    /// `<host cache dir>/gates/<repository key>`.
    pub root: String,
    pub repository_key: String,
    pub budget_bytes: u64,
    /// Every sized entry, reclaimable or not.
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_inodes: Option<u64>,
    pub reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaimable_inodes: Option<u64>,
    pub held_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_inodes: Option<u64>,
    /// Bytes in the most recently used entry of each kind, kept because the
    /// next gate reuses them. Outside the budget, like held bytes.
    #[serde(default)]
    pub active_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_inodes: Option<u64>,
    /// Whether this plan was made with `--include-active-gate-cache`, which
    /// proposes those entries too at the cost of a cold next gate.
    #[serde(default)]
    pub include_active: bool,
    /// Repository-wide reasons every entry is held: live gate pidfiles and
    /// gate owner locks some process holds right now. Empty when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<String>,
    pub entries: Vec<GcGateCacheEntry>,
}

/// A large git-ignored directory that was deliberately not classified as
/// regenerable artifact output. This is evidence for an operator, never a GC
/// candidate: the broker does not infer that an arbitrary ignored directory is
/// safe to delete.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcDeclinedArtifact {
    pub session_id: i64,
    pub worktree_path: String,
    /// Path of the ignored directory relative to the worktree root.
    pub relative_dir: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
}

/// A host worktree root whose owning repository no longer exists.
///
/// Worktree storage is host-scoped but ownership records are repository-local,
/// so a deleted repository leaves its worktree tree with no database that can
/// ever account for it. The `.aethyme-worktree-root.json` breadcrumb is the
/// reverse pointer that makes these recoverable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcOrphanCandidate {
    pub repository_key: String,
    pub worktree_root: String,
    pub repository_root: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    /// Binds the reviewed plan to a registered root object, owner marker and
    /// saved filesystem identity. Older plans must be regenerated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_fingerprint: Option<String>,
    pub reason: String,
}

/// A recovery archive `finish cleanup resolve --archive` wrote for this
/// repository, past `recovery_archive_days` or no longer holding anything
/// unique. Only a reviewed `gc apply` removes one.
///
/// Every field is fixed when the archive is written, so a plan's digest does
/// not drift with the calendar: the age an operator sees is derived from
/// `created_at_ms` and the plan's evaluation time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRecoveryArchiveCandidate {
    pub path: String,
    pub session_id: i64,
    pub head: String,
    pub created_at_ms: i64,
    /// Every commit reached a delivery target and the archive holds no
    /// staged, unstaged or untracked changes: nothing in it exists only here.
    pub landed: bool,
    pub estimated_bytes: u64,
    pub reason: String,
}

/// Every archive under this repository's recovery archive directory, whether
/// or not a plan proposes it, so archives are never invisible. Reporting
/// only; not part of the digest.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RecoveryArchiveInventory {
    pub root: String,
    pub count: usize,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_created_at_ms: Option<i64>,
    /// Archives the broker cannot vouch for -- no readable broker manifest,
    /// another repository's, or a session this repository never recorded --
    /// each with the reason. Reported, never proposed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unowned: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcBlocker {
    pub kind: String,
    pub id: Option<i64>,
    pub reason: String,
}

/// A closed session's accepted queue checkpoint that still has a GC pin.
///
/// Releasing this record changes only broker metadata. The accepted session
/// head, integration commit, and tree remain available for cleanup provenance,
/// and no committed worktree or branch is touched.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcCheckpointPinRelease {
    pub session_id: i64,
    pub queue_entry_id: i64,
    pub recorded_at: i64,
    pub estimated_bytes: u64,
    pub reason: String,
}

/// An outstanding publication exposure past its stated retention age. The
/// plan names the exact row; only an explicit `gc apply` may expire it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcPublicationExposureExpiry {
    pub exposure_id: i64,
    pub queue_entry_id: i64,
    pub created_at: i64,
    pub age_days: u32,
    pub reason: String,
}

pub(crate) const GC_ENVIRONMENT_CACHE_IDENTITY_MISSING: &str = "environment_cache_identity_missing";

/// One unused entry of the host's environment build cache that belongs to
/// this repository and a reviewed `gc apply` may evict (#1275).
///
/// Chosen by the rule `env cache prune` applies: least recently used unused
/// builds while the whole cache is over its budget. Every field is part of
/// the authorization digest: an entry used between plan and apply has a new
/// `last_used_at_ms`, and approving the eviction of an idle build is not
/// approving the eviction of one that just became warm again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcEnvironmentCacheCandidate {
    /// Display path only. Eviction is bound by the cache-root and entry
    /// filesystem identities plus the relative repository/component/digest.
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repository: String,
    pub component: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cache_root: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_root_device: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_root_inode: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub entry_device: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub entry_inode: u64,
    /// The exact shared build key; GC retains entries that cannot prove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
    /// Set durably by `gc apply` before the first unlink, so a partial
    /// descriptor-relative removal can resume without reauthorizing a changed
    /// cache entry.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deletion_started: bool,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_ms: Option<i64>,
    pub reason: String,
}

impl GcEnvironmentCacheCandidate {
    /// Old saved plans predate the fields needed to bind eviction to the
    /// observed host cache root and relative entry identity.
    pub(crate) fn has_identity_bound_location(&self) -> bool {
        !self.repository.is_empty() && !self.cache_root.is_empty()
    }

    /// Return the historical build-reader lock tuple only when `.key` proves
    /// that it names this exact cache path. GC never invents a replacement
    /// coordination key from a path when saved metadata is missing or invalid.
    pub(crate) fn coordinated_build_lock(&self) -> Option<(&str, &str)> {
        let key = self.cache_key.as_deref()?;
        let encoded = key.strip_prefix("aethyme-env-build:")?;
        let (prefix, digest) = encoded.rsplit_once(':')?;
        let (repository, component) = prefix.rsplit_once(':')?;
        let repository_dir: String = repository
            .chars()
            .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
            .take(48)
            .collect();
        if repository.is_empty()
            || component != self.component
            || repository_dir != self.repository
            || self.digest.len() != 16
            || !self
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || !digest.starts_with(&self.digest)
        {
            return None;
        }
        Some((repository, key))
    }
}

/// This repository's part of the host environment cache, as `gc plan` found
/// it (#1275). Reporting only: the digest covers
/// [`GcPlan::environment_caches`], never this.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcEnvironmentCacheInventory {
    /// `<host state>/environments/cache/builds/<repository>`.
    pub root: String,
    /// Totals are withheld whenever the full host inventory did not complete.
    #[serde(default)]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_code: Option<String>,
    /// The whole cache's budget, shared by every repository.
    pub budget_bytes: u64,
    /// Every repository's builds, which the budget is measured against.
    pub host_total_bytes: Option<u64>,
    pub build_entries: Option<usize>,
    pub build_bytes: Option<u64>,
    pub in_use_entries: Option<usize>,
    pub in_use_bytes: Option<u64>,
    pub reclaimable_bytes: Option<u64>,
    /// Provision templates live outside Aethyme and hold no bytes here; only
    /// `env cache prune --all` evicts them, through `template_destroy`.
    pub template_entries: Option<usize>,
    /// Set when nothing is proposed because live use could not be known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// An aggregate view of the protections in a GC plan.
///
/// The individual blocker list remains the authoritative explanation for each
/// row. This companion view makes retained disk pressure and ageing actionable
/// by grouping it by the rule that held it, with the largest group first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcBlockerSummary {
    pub kind: String,
    pub count: usize,
    pub retained_bytes: u64,
    /// The row or session identifier of the oldest member, when the blocker
    /// kind has one. A null value means the kind only has path-level or
    /// otherwise unaddressable findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_recorded_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_age_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_policy_days: Option<u32>,
    #[serde(default)]
    pub age_exceeded: bool,
}

/// A byte-backed aggregation of the worktree blockers in a GC plan.
///
/// The individual blocker list remains the authoritative explanation for each
/// session. This companion view makes the retained disk pressure actionable by
/// grouping it by the rule that held it, with the largest group first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcWorktreeBlockerSummary {
    pub kind: String,
    pub count: usize,
    pub retained_bytes: u64,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct GcPlan {
    pub schema_version: u32,
    pub digest: String,
    /// Checks omitted by a bounded health pass. Such a plan is a report only
    /// and cannot describe an empty or complete candidate set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
    pub evaluated_at: i64,
    /// UTC-day floor used for retention-age decisions in schema 4 plans.
    /// Exact evaluation time remains separate for reporting and live checks.
    /// Missing on older plans and journals, which retain their exact-time rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_anchor_ms: Option<i64>,
    pub policy: RetentionPolicy,
    /// Unknown fields are ignored for forward compatibility, but remain in
    /// the plan so the operator sees exactly what this binary did not apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention_config_warnings: Vec<RetentionConfigWarning>,
    pub rows: Vec<GcRowCandidate>,
    pub files: Vec<GcFileCandidate>,
    pub worktrees: Vec<GcWorktreeCandidate>,
    pub artifacts: Vec<GcArtifactCandidate>,
    pub orphans: Vec<GcOrphanCandidate>,
    /// Entries of this repository's managed gate cache a reviewed `gc apply`
    /// may remove, least recently used first (#295).
    #[serde(default)]
    pub gate_caches: Vec<GcGateCacheCandidate>,
    /// Unused entries of the host environment build cache that belong to
    /// this repository, least recently used first (#1275).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_caches: Vec<GcEnvironmentCacheCandidate>,
    pub blockers: Vec<GcBlocker>,
    /// Recovery archives a reviewed `gc apply` may remove. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_archives: Vec<GcRecoveryArchiveCandidate>,
    /// Closed-session checkpoint pins that a reviewed `gc apply` may release.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoint_pin_releases: Vec<GcCheckpointPinRelease>,
    /// Publication exposures past policy age that a reviewed `gc apply` may
    /// move to the terminal `expired` state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub publication_exposure_expiries: Vec<GcPublicationExposureExpiry>,
    /// Protection counts and byte estimates grouped by blocker kind. This is
    /// reporting only and intentionally excluded from the authorization
    /// digest, like the other measured byte totals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocker_summary: Vec<GcBlockerSummary>,
    /// Retained worktree bytes grouped by the blocker that holds them. This
    /// is reporting only and intentionally excluded from the authorization
    /// digest, like the other measured byte totals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_blocker_summary: Vec<GcWorktreeBlockerSummary>,
    /// Large ignored directories outside the safe artifact catalog. These
    /// are reporting-only and excluded from the authorization digest.
    #[serde(default)]
    pub declined_artifacts: Vec<GcDeclinedArtifact>,
    pub estimated_reclaimable_bytes: u64,
    /// Known inode count the plan proposes to reclaim. None means at least one
    /// candidate has not been measured for inodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_reclaimable_inodes: Option<u64>,
    /// Every byte held by retained worktrees, whether or not this plan acts on
    /// it. Reporting only: excluded from the digest so measured sizes never
    /// invalidate an authorization.
    pub estimated_retained_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_retained_inodes: Option<u64>,
    /// Bytes this plan deliberately leaves in place because a retention or
    /// provenance gate blocked them.
    pub estimated_blocked_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_blocked_inodes: Option<u64>,
    /// Bytes in [`GcPlan::declined_artifacts`]. Kept separate from
    /// `estimated_reclaimable_bytes` so evidence can never be mistaken for a
    /// deletion authorization.
    #[serde(default)]
    pub estimated_declined_artifact_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_declined_artifact_inodes: Option<u64>,
    /// This repository's gate cache, held entries included. `None` when the
    /// per-user cache directory cannot be resolved at all.
    #[serde(default)]
    pub gate_cache: Option<GcGateCacheInventory>,
    /// This repository's part of the host environment cache. `None` when it
    /// has none, or the host state directory cannot be resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_cache: Option<GcEnvironmentCacheInventory>,
    /// Regenerable build output this plan would remove: build caches in
    /// finished sessions' worktrees plus gate cache candidates. Already part
    /// of `estimated_reclaimable_bytes`; broken out because it is the figure a
    /// gate refusing for disk headroom needs (#295).
    #[serde(default)]
    pub estimated_build_output_reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_build_output_reclaimable_inodes: Option<u64>,
    /// Directories under a broker worktree root that no session row claims
    /// (#176). Reporting only, and excluded from the digest for the same
    /// reason the byte totals are: this plan does not act on these, so a
    /// directory appearing or vanishing must not invalidate an operator's
    /// authorization to remove something else.
    ///
    /// Which rule the candidate lists above are ordered by, and therefore
    /// what a time-bounded `gc apply` will reach before its deadline.
    #[serde(default = "default_reclaim_order")]
    pub reclaim_order: crate::ReclaimOrder,
    /// Bytes above `retained_bytes_budget`. `0` within budget or unset.
    /// Reporting only: excluded from the digest with the other totals.
    #[serde(default)]
    pub retained_bytes_deficit: u64,
    /// Whether applying all of this plan would bring retention under budget.
    /// `false` with a non-zero deficit is a budget no reclamation can satisfy,
    /// which is a different problem from a backlog and reads differently.
    #[serde(default = "default_clears_budget")]
    pub clears_retained_bytes_budget: bool,
    /// What the byte totals are actually able to conclude about the budget.
    /// A plan assembled without walking the trees reports floors, and a floor
    /// answers "over budget" but never "within budget" (#176).
    #[serde(default = "default_budget_verdict")]
    pub budget_verdict: crate::BudgetVerdict,
    /// Directories whose bytes are missing from the totals above because
    /// nobody walked them -- retained worktrees and orphaned worktree roots
    /// alike. `0` on the full audit, which measures everything it lists.
    #[serde(default)]
    pub unmeasured_directory_count: usize,
    /// The oldest recorded measurement behind the byte totals.
    #[serde(default)]
    pub sizes_measured_at_ms: Option<i64>,
    /// Retained worktrees a recorded-size plan did not search for build
    /// directories because its scan budget ran out (#460), so `artifacts` is
    /// a floor. Always `0` on the full audit, and left out of the JSON when
    /// `0` so a measured plan's digest is unchanged.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub artifact_worktrees_not_scanned: usize,
    /// `None` only when re-reading a plan written before the sweep existed.
    /// That is deliberately not the same value as a sweep that found nothing:
    /// a plan that never looked must not read as a plan that looked and found
    /// a clean root.
    #[serde(default)]
    pub reconciliation: Option<crate::WorktreeReconciliation>,
    /// Closed sessions whose checkout is still on disk, whether or not GC
    /// proposes them. Reporting only; not part of the digest.
    #[serde(default)]
    pub closed_worktrees: ClosedWorktreeSummary,
    /// This repository's recovery archives. `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_archive_inventory: Option<RecoveryArchiveInventory>,
    /// The last unattended auto-cleanup pass: checkouts it removed with their
    /// proof, and the reason it kept each other candidate (#588). Reporting
    /// only; not part of the digest. `None` before any pass has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_cleanup: Option<crate::AutoCleanupReport>,
    /// Closed checkouts the checkout retirement lane keeps on purpose, by
    /// session id, with the refusing step's own words when it had any.
    /// Reporting only; not part of the digest. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkout_retirement_keeps: Vec<GcRetirementKeep>,
    /// Closed checkouts the retirement lane would remove past the 3-day
    /// deadline, overriding the listed codes, were enforcement on. Reporting
    /// only; not part of the digest. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkout_retirement_would_force: Vec<GcRetirementWouldForce>,
}

/// One closed checkout that retirement would force-remove.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRetirementWouldForce {
    pub session_id: i64,
    /// Time since the deadline anchor (`closed_at`, or `cleanup_completed_at`
    /// for the leftover folder of a cleaned session), in milliseconds.
    pub age_ms: i64,
    /// The transient keep codes the deadline would override.
    pub overridden_codes: Vec<String>,
}

/// One closed checkout the checkout retirement lane keeps on purpose.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRetirementKeep {
    pub session_id: i64,
    /// The precondition (`checkout_retirement_kept_<reason>`).
    pub reason: String,
    /// The refusing step's own words, bounded, when it had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub kept_at_ms: i64,
    pub attempts: u32,
}

/// Closed sessions whose checkout is still on disk.
///
/// A state-only close (`finish close`) keeps the worktree and branch, and
/// nothing else in the retention picture singles those out: one agent that
/// ended every task that way left 42 checkouts and 22 GB behind while status
/// listed one session. Counting them is cheap -- session rows plus one `stat`
/// each -- and the bytes come from recorded sizes, so this never walks a tree
/// and its byte total is a floor while `unmeasured_count` is non-zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ClosedWorktreeSummary {
    /// Broker-created checkouts of closed sessions still on disk.
    pub count: usize,
    /// Recorded bytes of those checkouts; a floor when `unmeasured_count > 0`.
    pub estimated_bytes: u64,
    /// Those checkouts nobody has sized yet.
    pub unmeasured_count: usize,
    /// Closed adopted checkouts still on disk. The broker did not create
    /// them and never removes them; they are counted so they are not
    /// invisible.
    pub adopted_count: usize,
    /// Retained worktrees the plan listed without judging eligibility,
    /// because the health-check budget ran out first (#460). The count of
    /// eligible ones is a floor while this is non-zero.
    #[serde(default)]
    pub eligibility_not_inspected_count: usize,
    /// Where to see which of them GC would reclaim, and why the rest are
    /// retained. `None` when there is nothing to review.
    pub command: Option<String>,
}

impl ClosedWorktreeSummary {
    /// Summarize from a cleanup plan and the closed session rows it came
    /// from. Only rows closed state-only count: a `cleaned` row whose
    /// directory survived is a failed removal, which cleanup reports itself.
    pub(crate) fn from_cleanup(
        plan: &crate::CleanupPlan,
        sessions: &[crate::Session],
        main_root: &Path,
    ) -> Self {
        let closed = |session: &crate::Session| {
            session.cleanup_state == crate::SessionCleanupState::Closed
                && session.cleanup_completed_at.is_none()
        };
        let mut summary = Self::default();
        for item in plan.worktrees.iter().filter(|item| item.worktree_present) {
            if !sessions
                .iter()
                .any(|session| session.id == item.session_id && closed(session))
            {
                continue;
            }
            summary.count += 1;
            match item.estimated_bytes {
                Some(bytes) => {
                    summary.estimated_bytes = summary.estimated_bytes.saturating_add(bytes)
                }
                None => summary.unmeasured_count += 1,
            }
        }
        let canonical_main =
            std::fs::canonicalize(main_root).unwrap_or_else(|_| main_root.to_path_buf());
        summary.adopted_count = sessions
            .iter()
            .filter(|session| session.origin == crate::SessionOrigin::Adopted && closed(session))
            .filter(|session| {
                let path = Path::new(&session.worktree_path);
                path.is_dir()
                    && !std::fs::canonicalize(path).is_ok_and(|path| path == canonical_main)
            })
            .count();
        summary.eligibility_not_inspected_count = plan.eligibility_not_inspected_count;
        if summary.count > 0 || summary.adopted_count > 0 {
            summary.command = Some("aethyme broker gc plan".into());
        }
        summary
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct GcApplyReport {
    pub digest: String,
    pub complete: bool,
    pub deadline_reached: bool,
    pub rows_removed: usize,
    pub files_completed: Vec<String>,
    /// Reviewed files retained instead of acted on, such as a gate log whose
    /// content changed after review. Each was dropped from the journal so it
    /// cannot pin the steps after it; none was deleted or rewritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_skipped: Vec<GcSkippedFile>,
    pub sessions_cleaned: Vec<i64>,
    pub artifacts_reclaimed: Vec<String>,
    pub orphans_removed: Vec<String>,
    /// Gate cache entries removed, as paths.
    pub gate_caches_reclaimed: Vec<String>,
    /// Environment build cache entries evicted, as paths (#1275).
    pub environment_caches_reclaimed: Vec<String>,
    pub checkpoint_pins_released: Vec<i64>,
    pub publication_exposures_expired: Vec<i64>,
    /// Recovery archives removed, as paths.
    #[serde(default)]
    pub recovery_archives_removed: Vec<String>,
    pub reclaimed_bytes: u64,
    pub failures: Vec<String>,
    pub recovery_action: Option<String>,
}

/// One reviewed file an apply retained, and why.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcSkippedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GcHealth {
    /// Checks omitted by a bounded doctor health pass; counts are floors while
    /// this list is non-empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
    pub policy: RetentionPolicy,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention_config_warnings: Vec<RetentionConfigWarning>,
    pub pending_recovery_digest: Option<String>,
    pub candidate_rows: usize,
    pub candidate_files: usize,
    pub candidate_worktrees: usize,
    pub candidate_artifacts: usize,
    pub candidate_orphans: usize,
    pub estimated_reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_reclaimable_inodes: Option<u64>,
    pub estimated_retained_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_retained_inodes: Option<u64>,
    pub estimated_blocked_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_blocked_inodes: Option<u64>,
    pub over_retained_bytes_budget: bool,
    pub retained_bytes_deficit: u64,
    pub clears_retained_bytes_budget: bool,
    pub reclaim_order: crate::ReclaimOrder,
    /// What the byte totals can conclude about the budget. `doctor` reads
    /// recorded sizes, so this is where an unmeasured remainder surfaces.
    pub budget_verdict: crate::BudgetVerdict,
    /// Directories whose bytes are missing from the totals above. Counts
    /// orphaned worktree roots as well as retained worktrees, because an
    /// unsized orphan is exactly as absent from the total.
    pub unmeasured_directory_count: usize,
    /// Retained worktrees not searched for build directories within the
    /// health-check budget; `candidate_artifacts` is a floor when non-zero.
    pub artifact_worktrees_not_scanned: usize,
    pub sizes_measured_at_ms: Option<i64>,
    pub blockers: usize,
    /// Directories under a broker worktree root that no session claims.
    pub unclaimed_worktree_count: usize,
    pub unclaimed_worktree_bytes: u64,
    /// Closed sessions whose checkout is still on disk.
    pub closed_worktrees: ClosedWorktreeSummary,
}

/// A plan written before ordering was policy-driven was ordered by session id,
/// which is what oldest-first approximates.
fn default_reclaim_order() -> crate::ReclaimOrder {
    crate::ReclaimOrder::OldestFirst
}

/// An older plan carried no budget verdict. Reading it as "cannot be cleared"
/// would raise an alarm about a plan nobody can re-evaluate.
fn default_clears_budget() -> bool {
    true
}

/// Every plan written before the cheap path existed came from the full walk,
/// so its totals were measurements. `Unknown` would claim those plans skipped
/// something; they did not.
fn default_budget_verdict() -> crate::BudgetVerdict {
    crate::BudgetVerdict::Within
}

impl GcPlan {
    pub fn finish_digest(&mut self) -> Result<(), serde_json::Error> {
        #[derive(serde::Serialize)]
        struct Authorization<'a> {
            schema_version: u32,
            #[serde(skip_serializing_if = "Option::is_none")]
            age_anchor_ms: Option<i64>,
            policy: &'a RetentionPolicy,
            rows: &'a [GcRowCandidate],
            files: Vec<AuthorizedFile<'a>>,
            worktrees: &'a [GcWorktreeCandidate],
            artifacts: &'a [GcArtifactCandidate],
            orphans: &'a [GcOrphanCandidate],
            // Omitted when empty, like the budget below, so a plan with no
            // gate cache candidates keeps the digest it had before gate
            // caches were inventoried.
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            gate_caches: &'a [GcGateCacheCandidate],
            // Omitted when empty for the same reason as gate caches.
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            recovery_archives: &'a [GcRecoveryArchiveCandidate],
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            environment_caches: &'a [GcEnvironmentCacheCandidate],
            blockers: &'a [GcBlocker],
            checkpoint_pin_releases: &'a [GcCheckpointPinRelease],
            publication_exposure_expiries: &'a [GcPublicationExposureExpiry],
        }
        let bytes = serde_json::to_vec(&Authorization {
            schema_version: self.schema_version,
            age_anchor_ms: self.age_anchor_ms,
            policy: &self.policy,
            rows: &self.rows,
            files: self.files.iter().map(AuthorizedFile::from).collect(),
            worktrees: &self.worktrees,
            artifacts: &self.artifacts,
            orphans: &self.orphans,
            gate_caches: &self.gate_caches,
            recovery_archives: &self.recovery_archives,
            environment_caches: &self.environment_caches,
            blockers: &self.blockers,
            checkpoint_pin_releases: &self.checkpoint_pin_releases,
            publication_exposure_expiries: &self.publication_exposure_expiries,
        })?;
        let bytes = if self.gate_caches.is_empty() {
            without_gate_cache_budget(bytes, self.policy.gate_cache_bytes_budget)
        } else {
            bytes
        };
        self.digest = format!("{:x}", Sha256::digest(bytes));
        Ok(())
    }
}

/// What a plan digest binds for one file candidate.
///
/// A gate log is deleted only while it still has the reviewed hash, so the
/// digest binds the whole candidate. The command metrics log is append-only,
/// and its rewrite is reviewed as "drop rows older than the cutoff": the
/// cutoff is bound by `age_anchor_ms` and `policy.command_metrics_days`, and
/// the hashes and sizes the plan saw are reporting only. Binding them would
/// make every plan unconfirmable, because each command appends a row.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum AuthorizedFile<'a> {
    Exact(&'a GcFileCandidate),
    MetricsTrim {
        path: &'a str,
        action: GcFileAction,
        trim: &'static str,
    },
}

impl<'a> From<&'a GcFileCandidate> for AuthorizedFile<'a> {
    fn from(candidate: &'a GcFileCandidate) -> Self {
        if candidate.action == GcFileAction::Rewrite && candidate.path == COMMAND_METRICS_LOG {
            Self::MetricsTrim {
                path: &candidate.path,
                action: candidate.action,
                trim: "rows_older_than_age_cutoff",
            }
        } else {
            Self::Exact(candidate)
        }
    }
}

/// The authorization bytes with `policy.gate_cache_bytes_budget` taken out.
///
/// The budget decides only which gate cache entries are candidates. With none,
/// it authorizes nothing, and leaving it in would change the digest of every
/// plan -- including one reviewed with a binary that predates the field --
/// for a setting that removes nothing. It is the last field of
/// [`RetentionPolicy`] and `rows` follows `policy`, so the serialized form is
/// exactly `,"gate_cache_bytes_budget":N},"rows":`; the struct order is fixed
/// at compile time and a test pins it.
fn without_gate_cache_budget(bytes: Vec<u8>, budget: u64) -> Vec<u8> {
    let needle = format!(r#","gate_cache_bytes_budget":{budget}}},"rows":"#);
    let text = String::from_utf8(bytes).expect("serde_json writes UTF-8");
    text.replacen(&needle, r#"},"rows":"#, 1).into_bytes()
}

fn is_zero_count(count: &usize) -> bool {
    *count == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn empty_plan(policy: RetentionPolicy) -> GcPlan {
        serde_json::from_value(serde_json::json!({
            "schema_version": 2, "digest": "", "evaluated_at": 0,
            "policy": policy, "rows": [], "files": [], "worktrees": [],
            "artifacts": [], "orphans": [], "blockers": [],
            "estimated_reclaimable_bytes": 0, "estimated_retained_bytes": 0,
            "estimated_blocked_bytes": 0,
        }))
        .unwrap()
    }

    /// Without gate cache candidates the budget authorizes nothing, so it
    /// must not move the digest -- and the digest is exactly the one a policy
    /// without the field produces, which is what an older binary computed.
    #[test]
    fn the_gate_cache_budget_leaves_a_plan_without_gate_caches_digest_alone() {
        let mut small = empty_plan(RetentionPolicy {
            gate_cache_bytes_budget: 1,
            ..RetentionPolicy::default()
        });
        let mut large = empty_plan(RetentionPolicy {
            gate_cache_bytes_budget: 1 << 40,
            ..RetentionPolicy::default()
        });
        small.finish_digest().unwrap();
        large.finish_digest().unwrap();
        assert_eq!(small.digest, large.digest);

        // Only the key order of the struct matters here; the reference is
        // rebuilt from the struct's own serialization with the field removed.
        let policy_text = serde_json::to_string(&RetentionPolicy::default()).unwrap();
        let stripped = policy_text.replacen(
            &format!(
                r#","gate_cache_bytes_budget":{}"#,
                RetentionPolicy::default().gate_cache_bytes_budget
            ),
            "",
            1,
        );
        assert_ne!(policy_text, stripped, "the field must be last and present");
        let legacy = format!(
            r#"{{"schema_version":2,"policy":{stripped},"rows":[],"files":[],"worktrees":[],"artifacts":[],"orphans":[],"blockers":[],"checkpoint_pin_releases":[],"publication_exposure_expiries":[]}}"#
        );
        let mut default = empty_plan(RetentionPolicy::default());
        default.finish_digest().unwrap();
        assert_eq!(default.digest, format!("{:x}", Sha256::digest(legacy)));

        // With a candidate the budget is part of what was authorized.
        let candidate = GcGateCacheCandidate {
            entry: "rust-v2".into(),
            cache_key: "rust-v2".into(),
            path: "/c/rust-v2".into(),
            estimated_bytes: 1,
            estimated_inodes: Some(2),
            last_used_at_ms: 1,
            age_days: 0,
            reason: String::new(),
        };
        small.gate_caches = vec![candidate.clone()];
        large.gate_caches = vec![candidate];
        small.finish_digest().unwrap();
        large.finish_digest().unwrap();
        assert_ne!(small.digest, large.digest);
    }

    #[test]
    fn gc_age_anchor_is_authorized_but_exact_evaluation_time_is_not() {
        let mut legacy = empty_plan(RetentionPolicy::default());
        legacy.schema_version = 3;
        legacy.age_anchor_ms = None;
        legacy.finish_digest().unwrap();
        let mut legacy_later = legacy.clone();
        legacy_later.evaluated_at = 123_456;
        legacy_later.finish_digest().unwrap();
        assert_eq!(legacy.digest, legacy_later.digest);

        let mut anchored = empty_plan(RetentionPolicy::default());
        anchored.schema_version = 4;
        anchored.age_anchor_ms = Some(86_400_000);
        anchored.finish_digest().unwrap();
        let mut different_anchor = anchored.clone();
        different_anchor.age_anchor_ms = Some(172_800_000);
        different_anchor.finish_digest().unwrap();
        assert_ne!(anchored.digest, different_anchor.digest);
    }

    #[test]
    fn missing_config_uses_conservative_bounded_defaults() {
        let repo = tempfile::tempdir().unwrap();
        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(policy, RetentionPolicy::default());
        assert!(policy.terminal_events_days >= policy.gate_results_days);
        assert!(policy.terminal_merge_queue_days >= policy.gate_results_days);
        assert!(policy.startup_budget_ms <= 25);
        assert_eq!(policy.closed_worktree_grace_hours, 24);
        assert!(!policy.compact_closed_worktrees);
        assert!(!policy.expire_abandoned_task_leases);
        assert_eq!(
            policy.compact_archive_minimum_retention_ms(),
            15 * 24 * 60 * 60 * 1_000
        );
        assert_eq!(policy.artifact_reclaim_days, 0);
        assert_eq!(policy.artifact_sweep_budget_ms, 5_000);
        assert_eq!(
            policy.artifact_sweep_headroom_bytes,
            16 * 1024 * 1024 * 1024
        );
        assert_eq!(policy.routine_size_budget_ms, 200);
        assert_eq!(policy.size_record_ttl_hours, 24);
        assert_eq!(policy.retained_bytes_budget, 1_073_741_824);
        assert!(policy.artefact_directories.is_empty());
    }

    #[test]
    fn task_lease_expiry_requires_explicit_boolean_opt_in() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        let config = repo.path().join(BROKER_CONFIG_RELPATH);
        std::fs::write(
            &config,
            "[retention]\nexpire_abandoned_task_leases = true\n",
        )
        .unwrap();
        assert!(
            load_retention_policy(repo.path())
                .unwrap()
                .expire_abandoned_task_leases
        );
        std::fs::write(
            &config,
            "[retention]\nexpire_abandoned_task_leases = \"yes\"\n",
        )
        .unwrap();
        assert!(load_retention_policy(repo.path()).is_err());
    }

    #[test]
    fn partial_policy_preserves_new_field_defaults_across_upgrades() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\ngate_results_days = 14\n",
        )
        .unwrap();

        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(policy.gate_results_days, 14);
        assert_eq!(
            policy.terminal_events_days,
            RetentionPolicy::default().terminal_events_days
        );
        assert_eq!(
            policy.startup_budget_ms,
            RetentionPolicy::default().startup_budget_ms
        );
    }

    #[test]
    fn configured_artifact_directories_are_additive_and_path_scoped() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nartefact_directories = [\".pnpm-store\", \"cache\"]\n",
        )
        .unwrap();

        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(
            policy.artefact_directories,
            vec![".pnpm-store".to_string(), "cache".to_string()]
        );

        for directory in ["", ".", "..", "nested/cache", "/tmp", "foo\\bar"] {
            let policy = RetentionPolicy {
                artefact_directories: vec![directory.into()],
                ..RetentionPolicy::default()
            };
            assert!(
                matches!(
                    policy.validate(),
                    Err(RetentionConfigError::InvalidValue {
                        field: "artefact_directories",
                        ..
                    })
                ),
                "{directory:?} should not escape one directory component"
            );
        }

        for directory in [
            ".aethyme", ".git", "SRC", "lib", "tests", "docs", "examples",
        ] {
            let policy = RetentionPolicy {
                artefact_directories: vec![directory.into()],
                ..RetentionPolicy::default()
            };
            assert!(
                matches!(
                    policy.validate(),
                    Err(RetentionConfigError::InvalidValue {
                        field: "artefact_directories",
                        ..
                    })
                ),
                "{directory:?} should remain outside the configurable artifact catalog"
            );
        }
    }

    /// The built-in catalog and the protected list describe the same
    /// directories from opposite sides, and nothing else keeps them agreeing.
    /// A built-in artefact that is also protected would make the two contradict
    /// each other; an unrecoverable data root that is not protected is exactly
    /// the loss the fixed catalog was written to prevent.
    #[test]
    fn protected_names_cover_unrecoverable_roots_without_contradicting_the_catalog() {
        for name in ["target", "node_modules", ".venv", "build", "dist"] {
            assert!(
                crate::is_artefact_directory(name),
                "{name} must stay in the built-in artefact catalog"
            );
            assert!(
                is_safe_artefact_directory_name(name),
                "{name} is a built-in artefact and must not also be protected"
            );
        }

        // Ignored, large, and not rebuildable from the repository -- the
        // combination that makes an operator want to list them and makes the
        // removal permanent.
        for name in ["data", "fixtures", "logs", "coverage"] {
            assert!(
                !crate::is_artefact_directory(name),
                "{name} must not be a built-in artefact"
            );
            assert!(
                !is_safe_artefact_directory_name(name),
                "{name} must stay outside the configurable artefact catalog"
            );
        }
    }

    #[test]
    fn retention_field_allowlist_matches_serialized_policy_keys() {
        let serialized = toml::Value::try_from(RetentionPolicy::default()).unwrap();
        let serialized_fields = serialized
            .as_table()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let allowlisted_fields = RETENTION_POLICY_FIELDS
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();

        assert_eq!(
            serialized_fields, allowlisted_fields,
            "retention parsing allowlist must stay in lockstep with RetentionPolicy"
        );
    }

    #[test]
    fn unknown_fields_warn_and_known_values_still_apply() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nartifact_sweep_budget_ms = 0\nroutine_size_budget_ms = 0\nfuture_sweep_days = 14\n",
        )
        .unwrap();

        let report = load_retention_policy_report(repo.path()).unwrap();
        assert_eq!(report.policy.artifact_sweep_budget_ms, 0);
        assert_eq!(report.policy.routine_size_budget_ms, 0);
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].field, "retention.future_sweep_days");
        assert!(
            report.warnings[0]
                .message
                .contains("known retention settings remain active")
        );
        assert_eq!(load_retention_policy(repo.path()).unwrap(), report.policy);
    }

    #[test]
    fn unknown_top_level_fields_use_broker_configuration_warning() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "future_broker_setting = true\n[retention]\n",
        )
        .unwrap();

        let report = load_retention_policy_report(repo.path()).unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].field, "broker.future_broker_setting");
        assert!(
            report.warnings[0]
                .message
                .contains("unknown broker configuration field")
        );
        assert!(!report.warnings[0].message.contains("retention schema 0"));
    }

    #[test]
    fn unsupported_schema_is_checked_before_unknown_fields() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nschema_version = 2\nfuture_sweep_days = 14\n",
        )
        .unwrap();

        assert!(matches!(
            load_retention_policy_report(repo.path()),
            Err(RetentionConfigError::UnsupportedSchema {
                found: 2,
                supported: RETENTION_POLICY_SCHEMA_VERSION,
            })
        ));
    }

    #[test]
    fn invalid_known_values_still_fail_closed() {
        let cases = [
            "[retention]\nterminal_events_days = 0\n",
            "[retention]\nstartup_budget_ms = 5001\n",
            "[retention]\nretained_bytes_budget = 1125899906842625\n",
        ];
        for text in cases {
            let repo = tempfile::tempdir().unwrap();
            std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
            std::fs::write(repo.path().join(BROKER_CONFIG_RELPATH), text).unwrap();
            assert!(load_retention_policy(repo.path()).is_err(), "{text}");
        }
    }

    /// The no-work window validates like the other session windows, is
    /// disabled by zero (its own or the main window's) and never exceeds the
    /// main window.
    #[test]
    fn the_no_work_window_is_validated_disabled_and_clamped() {
        let policy = |no_work: u32, abandoned: u32| RetentionPolicy {
            session_no_work_abandoned_after_hours: no_work,
            session_abandoned_after_hours: abandoned,
            ..RetentionPolicy::default()
        };
        assert_eq!(
            RetentionPolicy::default().session_no_work_abandoned_after_hours,
            4
        );
        assert!(policy(8_760, 72).validate().is_ok());
        assert!(matches!(
            policy(8_761, 72).validate(),
            Err(RetentionConfigError::InvalidValue {
                field: "session_no_work_abandoned_after_hours",
                ..
            })
        ));
        assert_eq!(policy(4, 72).no_work_abandonment_window_ms(), 4 * 3_600_000);
        assert_eq!(policy(0, 72).no_work_abandonment_window_ms(), 0);
        assert_eq!(policy(4, 0).no_work_abandonment_window_ms(), 0);
        assert_eq!(
            policy(100, 72).no_work_abandonment_window_ms(),
            72 * 3_600_000
        );
    }
}
