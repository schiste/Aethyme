//! Local collections. Only metadata and verified pointers enter the broker.
use crate::Broker;
use aethyme_graph_schema::knowledge::Visibility;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

mod close;
pub use close::{Closure, Finding};
mod media;
mod registry;
pub mod retention;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Diagram,
    Trace,
    Screenshot,
    Recording,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    Transient,
    Protected,
    Durable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Closing,
    Distilled,
    Archived,
    Grace,
    Eligible,
    Reclaimed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub sha256: String,
    pub bytes: u64,
    pub kind: MediaKind,
    pub visibility: Visibility,
    pub retention: Retention,
    pub summary: String,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub revision: u64,
    pub artifacts: Vec<Artifact>,
    pub logical_bytes: u64,
    pub unique_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Initiative {
    pub owner_session: i64,
    pub revision: u64,
    pub objective: String,
    pub scope: Vec<String>,
    pub milestones: Vec<String>,
    pub status: Status,
    pub visibility: Visibility,
    pub retention: Retention,
    pub artifacts: Vec<Artifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure: Option<Closure>,
}

/// Supplied by trusted caller policy, never taken from an artifact.
pub struct Access {
    pub clearance: Visibility,
    pub max_bytes: u64,
    pub approved_durable: bool,
    pub offline: bool,
}

fn enabled() -> bool {
    std::env::var("AETHYME_KNOWLEDGE_K7").as_deref() == Ok("1")
}

impl Initiative {
    pub fn summary(&self, clearance: Visibility) -> Option<Summary> {
        if self.visibility > clearance {
            return None;
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut report = Summary {
            revision: self.revision,
            artifacts: vec![],
            logical_bytes: 0,
            unique_bytes: 0,
        };
        for item in self.artifacts.iter().filter(|a| a.visibility <= clearance) {
            report.logical_bytes = report.logical_bytes.saturating_add(item.bytes);
            if seen.insert((&item.sha256, item.visibility)) {
                report.unique_bytes = report.unique_bytes.saturating_add(item.bytes);
            }
            report.artifacts.push(item.clone());
        }
        Some(report)
    }
}
