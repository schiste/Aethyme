//! The inventory of workspaces found in manifests.

use super::*;

mod ancestry;
mod commands;
mod discover;
mod kind;
mod manifest;
mod paths;
mod projection;
mod ranking;

pub(in crate::onboarding) use ancestry::is_descendant_root;
pub(in crate::onboarding) use ancestry::is_within_root;
pub(in crate::onboarding) use ancestry::nearest_ancestor_root;
pub(in crate::onboarding) use ancestry::path_depth;
pub(in crate::onboarding) use commands::tracked_workflow_text;
pub(in crate::onboarding) use commands::workspace_commands;
pub(in crate::onboarding) use manifest::file_name;
pub(in crate::onboarding) use manifest::has_manifest;
pub(in crate::onboarding) use manifest::lockfile_matches;
pub(in crate::onboarding) use manifest::manifest_candidate;
pub(in crate::onboarding) use paths::join_repo_path;
pub(in crate::onboarding) use paths::normalized_path_components;
pub(in crate::onboarding) use paths::parent_path;
pub(in crate::onboarding) use paths::workspace_relative_member;
pub(in crate::onboarding) use projection::workspace_value;

// ── repository fact collection ──────────────────────────────────────────────

pub(in crate::onboarding) const MANIFEST_NAMES: [&str; 14] = [
    "package.json",
    "pnpm-workspace.yaml",
    "pyproject.toml",
    "Cargo.toml",
    "composer.json",
    "go.mod",
    "Makefile",
    "justfile",
    "Justfile",
    "Procfile",
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
];

pub(in crate::onboarding) const LOCKFILE_NAMES: [&str; 9] = [
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "uv.lock",
    "poetry.lock",
    "Pipfile.lock",
    "composer.lock",
    "go.sum",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::onboarding) enum WorkspaceManifestKind {
    Cargo,
    Python,
    Node,
    Pnpm,
    Go,
    Composer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::onboarding) struct WorkspaceCommand {
    pub(in crate::onboarding) kind: String,
    pub(in crate::onboarding) command: String,
    pub(in crate::onboarding) source: String,
    pub(in crate::onboarding) confidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::onboarding) struct WorkspaceEvidence {
    pub(in crate::onboarding) kind: String,
    pub(in crate::onboarding) detail: String,
    pub(in crate::onboarding) confidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::onboarding) struct WorkspaceDescriptor {
    pub(in crate::onboarding) root: String,
    pub(in crate::onboarding) manifest_path: String,
    pub(in crate::onboarding) manifest_kind: WorkspaceManifestKind,
    pub(in crate::onboarding) package_manager: String,
    pub(in crate::onboarding) languages: Vec<String>,
    pub(in crate::onboarding) members: Vec<String>,
    pub(in crate::onboarding) lockfiles: Vec<String>,
    pub(in crate::onboarding) candidate_commands: Vec<WorkspaceCommand>,
    pub(in crate::onboarding) evidence: Vec<WorkspaceEvidence>,
    pub(in crate::onboarding) confidence: String,
    pub(in crate::onboarding) source_file_count: usize,
    pub(in crate::onboarding) executable_entrypoint_count: usize,
    pub(in crate::onboarding) ci_mention_count: usize,
    pub(in crate::onboarding) declares_workspace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::onboarding) struct WorkspaceInventory {
    pub(in crate::onboarding) manifests: Vec<String>,
    pub(in crate::onboarding) workspaces: Vec<WorkspaceDescriptor>,
}

#[derive(Debug)]
pub(in crate::onboarding) struct ManifestCandidate {
    pub(in crate::onboarding) path: String,
    pub(in crate::onboarding) root: String,
    pub(in crate::onboarding) kind: WorkspaceManifestKind,
    pub(in crate::onboarding) declares_workspace: bool,
    pub(in crate::onboarding) declared_members: Vec<String>,
    pub(in crate::onboarding) excluded_member_paths: Vec<String>,
    pub(in crate::onboarding) parsed: bool,
}
