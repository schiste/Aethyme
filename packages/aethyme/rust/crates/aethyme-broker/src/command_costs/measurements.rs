//! Measurements people and agents took on purpose.

use super::{log, place};

const FILE: &str = "command-measurements.jsonl";

/// One run under `resources measure`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Measurement {
    pub(crate) label: String,
    pub(crate) repository: Option<String>,
    pub(crate) ended_ms: i64,
    pub(crate) exit_code: i32,
    pub(crate) wall_ms: u64,
    pub(crate) cpu_ms: u64,
    /// `None` where memory cannot be read (outside macOS).
    pub(crate) peak_mib: Option<u64>,
    pub(crate) largest: Option<String>,
    pub(crate) processes: u32,
    pub(crate) phases: Vec<Phase>,
}

/// The time from one mark to the next.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Phase {
    pub(crate) name: String,
    pub(crate) wall_ms: u64,
    pub(crate) peak_mib: Option<u64>,
}

/// This repository's measurements, oldest first, `label`'s only when given.
pub(crate) fn history(label: Option<&str>) -> Vec<Measurement> {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return Vec::new();
    };
    let here = current_repository();
    let mut found: Vec<Measurement> = log::load(&directory, FILE);
    found.retain(|run| run.repository == here && label.is_none_or(|label| run.label == label));
    found
}

pub(crate) fn keep(measurement: &Measurement) -> std::io::Result<()> {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return Ok(());
    };
    std::fs::create_dir_all(&directory)?;
    log::append(&directory, FILE, measurement)
}

pub(super) fn current_repository() -> Option<String> {
    let path = place::repository(&std::env::current_dir().ok()?)?;
    Some(path.to_string_lossy().into_owned())
}
