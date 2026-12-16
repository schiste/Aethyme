//! The `[proof]` table of `.aethyme/config.toml`, read from the main
//! checkout. A missing file or table is the disabled default, so an unused
//! lane costs one config read and nothing else.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::lane::ProjectLane;

pub use super::config_lane::ProjectLaneConfig;
pub use super::config_limits::{ProofBudget, ProofKillCriteria};

/// The reference adapter shipped with Aethyme.
pub const DEFAULT_ADAPTER: &str = "packages/aethyme/scripts/adapters/code-proof-breeze.sh";

/// A validated `[proof]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProofConfig {
    pub enabled: bool,
    /// Repository-relative path of an executable adapter.
    pub adapter: String,
    /// Spawn a detached `proof run` after `broker push`; never waits.
    pub run_on_push: bool,
    /// After a detached `proof run`, post or update the summary comment on
    /// the session's pull request (`proof comment`).
    pub comment_on_pr: bool,
    /// Globs; empty selects nothing (explicit opt-in per area).
    pub risk_paths: Vec<String>,
    pub budget: ProofBudget,
    pub kill: ProofKillCriteria,
    /// `[proof.flight]`: independent of `enabled` above.
    pub flight: ProjectLaneConfig,
    /// `[proof.cert]`: independent of `enabled` above.
    pub cert: ProjectLaneConfig,
}

impl Default for ProofConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            adapter: DEFAULT_ADAPTER.into(),
            run_on_push: false,
            comment_on_pr: false,
            risk_paths: Vec::new(),
            budget: ProofBudget::default(),
            kill: ProofKillCriteria::default(),
            flight: ProjectLaneConfig::default(),
            cert: ProjectLaneConfig::default(),
        }
    }
}

fn check_range(key: &str, value: u64, min: u64, max: u64) -> Result<(), String> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(format!("[proof] {key} = {value} is outside {min}..={max}"))
    }
}

impl ProofConfig {
    /// Parse and validate the `[proof]` table; `None` is the disabled default.
    pub fn from_value(value: Option<&toml::Value>) -> Result<Self, String> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        let config: Self = value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| format!("[proof]: {}", error.message()))?;
        let adapter = Path::new(&config.adapter);
        if config.adapter.trim().is_empty()
            || adapter.is_absolute()
            || adapter
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(format!(
                "[proof] adapter {:?} must be a repository-relative path without `..`",
                config.adapter
            ));
        }
        for glob in &config.risk_paths {
            globset::Glob::new(glob)
                .map_err(|error| format!("[proof] risk_paths glob {glob:?}: {error}"))?;
        }
        let budget = config.budget;
        check_range(
            "budget.max_targets_per_pr",
            budget.max_targets_per_pr.into(),
            1,
            100,
        )?;
        check_range(
            "budget.max_runs_per_day",
            budget.max_runs_per_day.into(),
            1,
            1_000,
        )?;
        check_range(
            "budget.max_tokens_per_target",
            budget.max_tokens_per_target,
            1_000,
            50_000_000,
        )?;
        check_range(
            "budget.max_tokens_per_day",
            budget.max_tokens_per_day,
            budget.max_tokens_per_target,
            1_000_000_000,
        )?;
        check_range(
            "budget.max_wall_seconds_per_target",
            budget.max_wall_seconds_per_target,
            1,
            86_400,
        )?;
        let kill = config.kill;
        check_range("kill.window_days", kill.window_days.into(), 1, 365)?;
        check_range("kill.min_targets", kill.min_targets.into(), 1, 100_000)?;
        check_range(
            "kill.min_confirmed_bugs",
            kill.min_confirmed_bugs.into(),
            0,
            100_000,
        )?;
        check_range(
            "kill.max_tokens_per_confirmed_bug",
            kill.max_tokens_per_confirmed_bug,
            1,
            u64::MAX,
        )?;
        super::config_lane_check::validate(ProjectLane::Flight, &config.flight)?;
        super::config_lane_check::validate(ProjectLane::Cert, &config.cert)?;
        Ok(config)
    }

    /// Read `[proof]` from `<main_root>/.aethyme/config.*`. A missing file or
    /// table is the disabled default; an invalid table is an error.
    pub fn load(main_root: &Path) -> Result<Self, String> {
        let _span = crate::phase_telemetry::span("proof_config_load");
        let text = match aethyme_config::read_config_toml(
            &main_root.join(aethyme_config::CONFIG_DIR),
            "config",
        ) {
            Ok(Some((_, text))) => text,
            Ok(None) => return Ok(Self::default()),
            Err(error) => return Err(error.to_string()),
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse .aethyme/config.toml: {error}"))?;
        Self::from_value(root.get("proof"))
    }
}
