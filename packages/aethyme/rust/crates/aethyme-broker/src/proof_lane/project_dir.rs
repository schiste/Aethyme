//! Where a project lives and what the broker remembers about it between
//! sessions. A project is a persistent plain copy of the repository at
//! `<main>/.aethyme/proof-projects/<lane>/<name>/`: broker-owned source files
//! plus the human-and-agent-owned `.code-proof/` state. State, not artifacts:
//! no sweep touches this tree. The sidecar next to it
//! (`<lane>/<name>.state.json`) records the files the last refresh wrote and
//! the owner-only digest manifest the last session ended with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::lane::ProjectLane;

/// Relative to the main checkout.
pub const PROJECTS_DIR: &str = ".aethyme/proof-projects";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sidecar {
    /// The revision the workdir's source files were last refreshed to.
    pub head: Option<String>,
    /// Relative paths the last refresh wrote (never under `.code-proof`).
    pub files: Vec<String>,
    /// Owner-only manifest at the end of the last session; `None` before the
    /// first session, which therefore reports no change.
    pub pinned: Option<BTreeMap<String, String>>,
}

pub fn workdir(main_root: &Path, lane: ProjectLane, name: &str) -> PathBuf {
    main_root.join(PROJECTS_DIR).join(lane.as_str()).join(name)
}

fn sidecar_path(main_root: &Path, lane: ProjectLane, name: &str) -> PathBuf {
    main_root
        .join(PROJECTS_DIR)
        .join(lane.as_str())
        .join(format!("{name}.state.json"))
}

/// A missing or unreadable sidecar is the empty one: the next refresh then
/// re-copies every file and removes none, and the digest has no baseline.
pub fn load_sidecar(main_root: &Path, lane: ProjectLane, name: &str) -> Sidecar {
    std::fs::read(sidecar_path(main_root, lane, name))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_sidecar(
    main_root: &Path,
    lane: ProjectLane,
    name: &str,
    sidecar: &Sidecar,
) -> std::io::Result<()> {
    let path = sidecar_path(main_root, lane, name);
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec_pretty(sidecar).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(temporary, path)
}
