//! `target.json` of a project session (`aethyme.proof-adapter/v1`, project
//! lanes): the lane, the project's scope, the workdir the adapter runs in
//! and, absolute, every path its sandbox must not let the agent write.

use std::path::Path;

use serde::Serialize;

use super::adapter::{TARGET_SCHEMA, TargetBudget};
use super::config_lane::{ProjectLaneConfig, ProjectSpec};
use super::lane::ProjectLane;
use super::project_report::ProjectAction;

#[derive(Debug, Clone, Serialize)]
pub struct ProjectTarget {
    pub schema: &'static str,
    pub lane: ProjectLane,
    pub project: String,
    /// The scope given to the agent (repository-relative globs).
    pub paths: Vec<String>,
    /// The persistent workdir; the adapter runs with it as its cwd.
    pub repo_root: String,
    pub revision: String,
    pub action: &'static str,
    /// Absolute: the lane's state directory inside the workdir.
    pub state_dir: String,
    /// Absolute files and directories the sandbox denies writing: the owner's
    /// directories and every spec module that exists now.
    pub owner_only: Vec<String>,
    /// Absolute globs for the permission rules (trusted spec modules).
    pub owner_only_globs: Vec<String>,
    pub allow_semantics_extension: bool,
    /// The skill directory the broker checks the semantics of; the adapter
    /// uses it as `CODE_PROOF_SKILL_DIR`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_dir: Option<String>,
    pub budget: TargetBudget,
}

impl ProjectTarget {
    pub fn new(
        (lane, config, spec): (ProjectLane, &ProjectLaneConfig, &ProjectSpec),
        workdir: &Path,
        head: &str,
        action: ProjectAction,
    ) -> Self {
        let state = workdir.join(lane.state_dir());
        Self {
            schema: TARGET_SCHEMA,
            lane,
            project: spec.name.clone(),
            paths: spec.paths.clone(),
            repo_root: workdir.display().to_string(),
            revision: head.to_string(),
            action: action.as_str(),
            state_dir: state.display().to_string(),
            owner_only: super::owner_files::denied_paths(lane)
                .iter()
                .map(|relative| workdir.join(relative).display().to_string())
                .chain(super::owner_files::existing_spec_modules(workdir, lane))
                .collect(),
            owner_only_globs: if lane == ProjectLane::Cert {
                vec![format!("{}/**/*Spec.lean", state.display())]
            } else {
                Vec::new()
            },
            allow_semantics_extension: config.allow_semantics_extension,
            skill_dir: (lane == ProjectLane::Flight)
                .then(|| super::semantics_check::skill_dir(config))
                .flatten()
                .map(|dir| dir.display().to_string()),
            budget: TargetBudget {
                max_tokens: config.budget.max_tokens_per_session,
                max_wall_seconds: config.budget.max_wall_seconds_per_session,
            },
        }
    }
}
