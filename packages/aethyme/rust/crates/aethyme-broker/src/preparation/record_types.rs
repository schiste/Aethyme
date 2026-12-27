//! Cache outcomes, records and timings.

use super::*;

/// Whether a preparation found its checkout current for the key it computed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PreparationCacheOutcome {
    pub hit: bool,
    /// On a miss: the preparation state before this run and why; a runtime
    /// whose probe output or executable changed is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss_reason: Option<String>,
}

impl PreparationCacheOutcome {
    pub(super) fn hit() -> Self {
        Self {
            hit: true,
            miss_reason: None,
        }
    }

    pub(super) fn miss(status: &PreparationStatus) -> Self {
        Self {
            hit: false,
            miss_reason: Some(format!("{}: {}", status.state.as_str(), status.reason)),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct PreparationRecord {
    pub(super) schema_version: u32,
    pub(super) session_id: i64,
    pub(super) state: PreparationState,
    pub(super) digest: String,
    pub(super) source_digest: String,
    pub(super) started_at: i64,
    pub(super) completed_at: Option<i64>,
    pub(super) failed_step: Option<String>,
    pub(super) exit_code: Option<i32>,
    pub(super) host_lease_id: Option<String>,
    pub(super) host_lease_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) package_store: Option<package_store::PackageStoreReport>,
    /// The runtime probes this preparation ran, with their executables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) runtimes: Vec<package_store::RuntimeIdentity>,
    /// Each configured step's wall time and how it ended, in configuration
    /// order; steps after a failure are `skipped`. Absent in records written
    /// before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) steps: Vec<PreparationStepTiming>,
}

/// One configured step's timing, for the command metric's
/// `preparation_steps` attachment and the preparation record. Plain strings,
/// every field defaulted, so a record written by a newer binary with another
/// outcome still reads.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct PreparationStepTiming {
    /// The step's 0-based position in `.aethyme/prepare.toml` `[[steps]]`.
    pub(super) index: usize,
    pub(super) name: String,
    /// `repository_shared` or `worktree_local`.
    pub(super) cache: String,
    /// `online` or `offline`: which configured command the step used;
    /// `skipped` when the step was not reached. For `error` and `unknown` it
    /// names the command the step would run, not proof that it spawned.
    pub(super) mode: String,
    pub(super) duration_ms: u64,
    /// `ok`, `failed` or `timed_out`: how the step's command ended, judged by
    /// its exit alone (the ownership audit's verdict is reported by the
    /// guarded exec, not here; a step whose command succeeded but whose
    /// outputs are missing is `ok` and the record's `failed_step` names it).
    /// `error`: the broker failed the step without a command result.
    /// `unknown`: the command's outcome or cleanup could not be established.
    /// `skipped`: the step was not reached.
    pub(super) outcome: String,
}

impl PreparationStepTiming {
    pub(super) fn ran(
        index: usize,
        step: &PreparationStep,
        offline: bool,
        elapsed: Duration,
        outcome: &'static str,
    ) -> Self {
        Self {
            index,
            name: step.name.clone(),
            cache: preparation_cache_kind(step.cache).into(),
            mode: if offline { "offline" } else { "online" }.into(),
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            outcome: outcome.into(),
        }
    }

    pub(super) fn skipped(index: usize, step: &PreparationStep) -> Self {
        Self {
            index,
            name: step.name.clone(),
            cache: preparation_cache_kind(step.cache).into(),
            mode: "skipped".into(),
            duration_ms: 0,
            outcome: "skipped".into(),
        }
    }
}
