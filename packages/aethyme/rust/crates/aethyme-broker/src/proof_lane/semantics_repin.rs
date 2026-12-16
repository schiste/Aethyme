//! `proof project flight repin-semantics`: the only way out of
//! `semantics_tainted`. The broker cleans and rebuilds the shared semantics
//! itself, digests the result and writes it as the new pin, clearing the
//! taint. The clean deletes the whole `.lake`, `.lake/packages` included
//! (`lake clean` leaves packages, where a tampered dependency would survive),
//! and the dependencies are fetched afresh.

use std::path::Path;

use serde::Serialize;

use super::config::ProofConfig;
use super::lane::ProjectLane;
use super::project_lock::{LANE_LOCK, try_lock};

pub const REPIN_SCHEMA: &str = "aethyme.proof-semantics-repin/v1";

#[derive(Debug, Clone, Serialize)]
pub struct RepinReport {
    pub schema: &'static str,
    pub status: &'static str,
    /// The taint this cleared, if the semantics was tainted.
    pub cleared: Option<String>,
    pub digest: Option<String>,
    pub error: Option<String>,
}

fn refused(status: &'static str, error: Option<String>) -> RepinReport {
    RepinReport {
        schema: REPIN_SCHEMA,
        status,
        cleared: None,
        digest: None,
        error,
    }
}

pub fn repin(config: &ProofConfig, main_root: &Path) -> RepinReport {
    let lane = &config.flight;
    if !lane.enabled {
        return refused("disabled", None);
    }
    let Some(skill) = super::semantics_check::skill_dir(lane) else {
        return refused(
            "semantics_unavailable",
            Some("no skill directory is configured ([proof.flight] skill_dir)".into()),
        );
    };
    // No session may run while the outputs are rebuilt.
    let _lock = match try_lock(main_root, ProjectLane::Flight, LANE_LOCK) {
        Ok(Some(lock)) => lock,
        Ok(None) => return refused("lane_busy", None),
        Err(error) => return refused("lane_busy", Some(error.to_string())),
    };
    let dir = skill.join("semantics");
    if let Err(error) = super::semantics_build::probe((main_root, &skill), lane) {
        return refused("semantics_unavailable", Some(error));
    }
    if let Err(error) = super::semantics_build::build((main_root, &skill), lane, true) {
        return refused("semantics_build_failed", Some(error));
    }
    let digest = match super::semantics_digest::digest(&dir) {
        Ok(digest) => digest,
        Err(error) => return refused("semantics_unavailable", Some(error.to_string())),
    };
    let (revision, toolchain) = super::semantics_build::key(&dir);
    let cleared = super::semantics_check::tainted(main_root);
    let pin = super::semantics_pin::SemanticsPin {
        schema: super::semantics_pin::PIN_SCHEMA.into(),
        revision,
        toolchain,
        digest: digest.clone(),
        pinned_at: crate::audit::format_utc_ms(crate::clock::epoch_ms()),
        tainted: None,
    };
    match super::semantics_pin::save(main_root, &pin) {
        Ok(()) => RepinReport {
            schema: REPIN_SCHEMA,
            status: "repinned",
            cleared,
            digest: Some(digest),
            error: None,
        },
        Err(error) => refused("semantics_unavailable", Some(error)),
    }
}
