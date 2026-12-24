//! Disabled K2 authoritative store. No implicit migration or fallback.
use aethyme_graph_schema::knowledge::domains::{self, Domain, Terms};
use aethyme_graph_schema::knowledge::{
    Edge, Graph, Kind, Layer, Node, ProfileRef, VERSION,
    profiles::{Editorial, Lifecycle, Profile, Resource},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod apply;
mod approval;
pub use approval::{approve, wording};
mod candidate;
pub use candidate::check_candidate;
mod codec;
pub use codec::digest;
mod disk;
pub use disk::{ReadSession, from_blobs, load_served};
mod lock;
pub use lock::writer_lock;
pub mod policy;
pub mod reconcile;
mod records;
mod timing;
pub use timing::take_timings;
#[cfg(test)]
mod refusal_tests;
#[cfg(test)]
mod tests;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub node: Node,
    pub governance: Option<Domain>,
    pub terms: Option<Terms>,
    pub resource: Option<Resource>,
    pub links: BTreeSet<Edge>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        entry: Box<Entry>,
    },
    Link {
        edge: Edge,
    },
    RefreshDocument {
        entry: Box<Entry>,
    },
    Amend {
        resource: Box<Resource>,
    },
    Transition {
        id: String,
        revision: String,
        lifecycle: Lifecycle,
    },
    Propose {
        entry: Box<Entry>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_revision: String,
    pub idempotency_key: String,
    pub changes: Vec<Change>,
}

#[derive(Debug, Default, Serialize)]
pub struct Receipt {
    pub revision: String,
    pub duplicate: bool,
    pub diff: Vec<String>,
    pub bytes_written: usize,
    pub records_rewritten: usize,
    pub serialization_us: u128,
    pub recovery_us: u128,
    pub publication_hold_us: u128,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    shards: BTreeMap<String, String>,
    requests: BTreeMap<String, String>,
}

#[derive(Default, Debug, Clone)]
pub struct Snapshot {
    manifest: Manifest,
    pub revision: String,
    pub entries: BTreeMap<String, Entry>,
}

pub fn load(root: &Path) -> Result<Snapshot> {
    disk::load(root, None)
}

pub fn mutate(root: &Path, request: &Request, dry_run: bool) -> Result<Receipt> {
    if std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() != Ok("1") {
        return Err("knowledge mutations disabled".into());
    }
    disk::transaction(root, request, dry_run, false)
}

/// Compare with a separately trusted manifest digest from Git or an earlier receipt.
pub fn verify(root: &Path, expected_revision: &str) -> Result<Snapshot> {
    let snapshot = load(root)?;
    if snapshot.revision != expected_revision {
        return Err("unexpected manifest revision".into());
    }
    Ok(snapshot)
}

/// Only this entry point accepts serialized mutations. Check duplicates before serde.
pub fn parse_request(line: &[u8]) -> Result<Request> {
    codec::read(line)
}
