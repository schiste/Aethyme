//! Validation of `[proof.flight]` and `[proof.cert]`: ranges, project names,
//! globs and the adapter path, with the same rules as `[proof]`.

use std::path::{Component, Path};

use super::config_lane::{ProjectBudget, ProjectLaneConfig};
use super::lane::ProjectLane;

/// `[a-z0-9-]{1,40}`.
pub fn valid_project_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn range(lane: ProjectLane, key: &str, value: u64, min: u64, max: u64) -> Result<(), String> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "[proof.{}] {key} = {value} is outside {min}..={max}",
            lane.as_str()
        ))
    }
}

fn check_budget(lane: ProjectLane, budget: ProjectBudget) -> Result<(), String> {
    range(
        lane,
        "budget.max_sessions_per_day",
        budget.max_sessions_per_day.into(),
        1,
        100,
    )?;
    range(
        lane,
        "budget.max_tokens_per_session",
        budget.max_tokens_per_session,
        1_000,
        500_000_000,
    )?;
    range(
        lane,
        "budget.max_wall_seconds_per_session",
        budget.max_wall_seconds_per_session,
        60,
        86_400,
    )?;
    range(
        lane,
        "budget.max_tokens_per_week",
        budget.max_tokens_per_week,
        budget.max_tokens_per_session,
        5_000_000_000,
    )
}

/// Validate one lane table; an unused (default) table always passes.
pub fn validate(lane: ProjectLane, config: &ProjectLaneConfig) -> Result<(), String> {
    let name = lane.as_str();
    if let Some(adapter) = &config.adapter {
        let path = Path::new(adapter);
        if adapter.trim().is_empty()
            || path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(format!(
                "[proof.{name}] adapter {adapter:?} must be a repository-relative path without `..`"
            ));
        }
    }
    if let Some(skill) = &config.skill_dir {
        if !Path::new(skill).is_absolute() {
            return Err(format!(
                "[proof.{name}] skill_dir {skill:?} must be absolute"
            ));
        }
        if lane == ProjectLane::Cert {
            return Err(
                "[proof.cert] skill_dir: only the flight lane digests the semantics".into(),
            );
        }
    }
    for (key, command) in [
        ("semantics_build", &config.semantics_build),
        ("semantics_clean", &config.semantics_clean),
    ] {
        if command.as_ref().is_some_and(|argv| argv.is_empty()) {
            return Err(format!("[proof.{name}] {key} must not be an empty command"));
        }
    }
    if config.allow_semantics_extension && lane == ProjectLane::Cert {
        return Err(
            "[proof.cert] allow_semantics_extension: the cert lane has no semantics extension"
                .into(),
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    for spec in &config.project {
        if !valid_project_name(&spec.name) || !seen.insert(spec.name.as_str()) {
            return Err(format!(
                "[proof.{name}] project name {:?} must be unique and match [a-z0-9-]{{1,40}}",
                spec.name
            ));
        }
        if spec.paths.is_empty() {
            return Err(format!(
                "[proof.{name}] project {:?} needs at least one path",
                spec.name
            ));
        }
        for glob in &spec.paths {
            globset::Glob::new(glob).map_err(|error| {
                format!(
                    "[proof.{name}] project {:?} path {glob:?}: {error}",
                    spec.name
                )
            })?;
        }
    }
    check_budget(lane, config.budget)
}
