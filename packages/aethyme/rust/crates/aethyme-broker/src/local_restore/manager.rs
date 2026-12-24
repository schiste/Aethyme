use super::*;
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};

mod binding;
mod importing;
mod rehearsal;
mod showing;
mod tree;

pub use binding::bind_receiver;
pub(super) use binding::digest;
use binding::native_spec;
pub use importing::import;
#[cfg(test)]
pub(super) use importing::import_with;
pub use rehearsal::rehearse;
#[cfg(test)]
pub(super) use rehearsal::rehearse_with;
use showing::load;
pub use showing::show;
#[cfg(unix)]
use tree::verify_tree;
#[cfg(not(unix))]
use tree::verify_tree;

static IMPORT: RecordSchema = RecordSchema {
    name: "aethyme.historical-import/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ImportSpec {
    profile: String,
    bundle: String,
    scope: Scope,
    receiver: String,
    target: String,
    epoch: String,
    header: String,
    sources: usize,
    records: usize,
    limitations: Vec<String>,
    status: String,
}

/// An opaque fresh native binding, never reconstructed from an imported record.
pub struct ReceivingBinding {
    spec: ImportSpec,
}

#[derive(Debug, Clone)]
pub struct HistoricalImport {
    pub id: RecordId,
    pub bundle: ObjectDigest,
    pub scope: Scope,
    pub sources: Vec<SourceSnapshotId>,
    pub records: Vec<RecordRef>,
    pub limitations: Vec<String>,
}
