//! R9.1 isolated upgrade laboratory. No code path accepts a live install.
use crate::install_health::{PairState, pair_state};
use aethyme_graph_schema::knowledge::VERSION;
use aethyme_graph_storage::knowledge;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

mod files;
mod generation;
#[cfg(test)]
mod tests;
mod transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    Fresh,
    PreviousPair,
    Offline,
    MixedPair,
    OldSession,
    InsufficientSpace,
    BeforeSwitch,
    AfterSwitch,
    CorruptBackup,
    RebuildFailure,
    Rollback,
    OptOut,
    DryRun,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub scenario: Scenario,
    pub outcome: &'static str,
    pub authoritative_records: usize,
    pub source_bytes: u64,
    pub peak_payload_bytes: u64,
    pub elapsed_us: u128,
    pub recovery_us: Option<u128>,
    pub backup_verified: bool,
    pub cache_eligible_after_ms: Option<i64>,
    pub surfaces_verified: usize,
    pub identities_preserved: bool,
    pub physical_disk_high_water: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    original: String,
    replacement: String,
    source: String,
    extra_bytes: u64,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Use only broker scratch. The laboratory creates its own private, empty
/// child and never executes binaries, loads hooks or contacts the network.
pub fn rehearse(scratch: &Path, scenario: Scenario) -> io::Result<Report> {
    if std::env::var("AETHYME_KNOWLEDGE_R9").as_deref() != Ok("1") {
        return Err(io::Error::other("upgrade rehearsals disabled"));
    }
    simulate(scratch, scenario)
}

fn simulate(scratch: &Path, scenario: Scenario) -> io::Result<Report> {
    let _span = crate::phase_telemetry::span("knowledge_upgrade_rehearsal");
    let started = Instant::now();
    let dir = tempfile::Builder::new()
        .prefix("knowledge-upgrade-")
        .tempdir_in(scratch)?;
    let root = dir.path();
    files::fixture(root, scenario)?;
    let baseline = files::inventory(root)?;
    let original = files::read(root, "current")?;
    let snapshot = knowledge::load(root).map_err(io::Error::other)?;
    let mut report = Report {
        scenario,
        outcome: "blocked",
        authoritative_records: snapshot.entries.len(),
        source_bytes: baseline.values().map(|bytes| bytes.len() as u64).sum(),
        peak_payload_bytes: 0,
        elapsed_us: 0,
        recovery_us: None,
        backup_verified: false,
        cache_eligible_after_ms: None,
        surfaces_verified: 0,
        identities_preserved: false,
        physical_disk_high_water: None,
    };
    report.peak_payload_bytes = report.source_bytes + original.len() as u64;
    if scenario == Scenario::OptOut {
        report.outcome = "opted_out";
    } else if let Some(reason) = generation::blocked(&original, scenario)? {
        report.outcome = reason;
    } else {
        let candidate = generation::rebuild(&snapshot)?;
        let plan = transaction::plan(&original, &candidate, &baseline)?;
        if scenario == Scenario::DryRun {
            report.outcome = "dry_run";
            if root.join("journal").exists() || root.join("backup").exists() {
                return Err(io::Error::other("dry run wrote state"));
            }
        } else {
            transaction::apply(root, &plan, &candidate, &mut report)?;
        }
    }
    let installed = files::read(root, "current")?;
    if report.outcome == "upgraded" {
        if installed != generation::rebuild(&snapshot)? {
            return Err(io::Error::other("incomplete generation"));
        }
        report.surfaces_verified = 4;
    } else if installed != original {
        return Err(io::Error::other("previous installation changed"));
    }
    report.identities_preserved =
        files::inventory(root)? == baseline && knowledge::verify(root, &snapshot.revision).is_ok();
    if !report.identities_preserved {
        return Err(io::Error::other("authoritative input changed"));
    }
    report.elapsed_us = started.elapsed().as_micros();
    Ok(report)
}
