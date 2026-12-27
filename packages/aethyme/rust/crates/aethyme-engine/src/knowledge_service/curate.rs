//! Opt-in publication of reviewed, bounded excerpts. No request or MCP route.
use super::*;
use aethyme_graph_schema::knowledge::{
    Edge, Kind, Layer, Node, ProfileRef, Relation, SourceRange, Visibility,
    domains::{self, Domain, Policy},
    profiles::*,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
pub(super) mod blob;
mod hierarchy;
pub(crate) mod passages;
mod plan;
pub(super) mod source;
#[cfg(test)]
mod tests;

type Outcome<T> = Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    domain: String,
    #[serde(default)]
    domain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    subdomains: Vec<Subdomain>,
    documents: Vec<Document>,
    /// Set by `publish`, whose selection is a file in the user's own checkout.
    /// A request keeps the smaller limit.
    #[serde(skip)]
    pub(super) publishing: bool,
    /// Published records to leave exactly as they are. Only `publish` sets it.
    #[serde(skip)]
    pub(super) held: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subdomain {
    slug: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    slug: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    home: Option<String>,
    title: String,
    path: String,
    first: u32,
    last: u32,
    language: String,
    #[serde(default)]
    references: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    implements: BTreeSet<String>,
}

pub(super) fn invoke(root: &Path, snapshot: &store::Snapshot, args: &[String]) -> Outcome<Value> {
    let [base, token] = args else {
        return Err("invalid");
    };
    if *base != snapshot.revision {
        return Err("stale");
    }
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(limits::REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid")?;
    let action = "`aethyme knowledge publish` takes a larger selection.";
    let (size, allowed) = (bytes.len(), limits::REQUEST_BYTES);
    limits::check("bytes on standard input (at least)", size, allowed, action)?;
    let selection = serde_json::from_slice(&bytes).map_err(|_| "invalid")?;
    run(root, snapshot, selection, token)
}

pub(super) fn run(
    root: &Path,
    snapshot: &store::Snapshot,
    choice: Selection,
    token: &str,
) -> Outcome<Value> {
    run_reading(root, snapshot, choice, token, &mut Default::default())
}

/// [`run`] keeping what it read, for a caller that runs one commit twice.
pub(super) fn run_reading(
    root: &Path,
    snapshot: &store::Snapshot,
    mut choice: Selection,
    token: &str,
    sources: &mut source::Sources,
) -> Outcome<Value> {
    let _span = crate::phase_spans::span("knowledge_curate");
    let (changes, extracts) = plan::build(root, snapshot, &mut choice, sources)?;
    let encoded = serde_json::to_vec(&(&snapshot.revision, &changes)).map_err(|_| "invalid")?;
    let request = store::Request {
        expected_revision: snapshot.revision.clone(),
        idempotency_key: format!("curate:{}", blake3::hash(&encoded).to_hex()),
        changes,
    };
    let receipt = store::mutate(root, &request, true).map_err(map_error)?;
    let preview = token == "preview";
    if !preview && token != receipt.revision {
        return Err("stale");
    }
    let revision = if preview {
        snapshot.revision.clone()
    } else {
        store::mutate(root, &request, false)
            .map_err(map_error)?
            .revision
    };
    Ok(
        json!({"schema_version":1,"ok":true,"status":"ok","revision":revision,"result":{
        "selection":choice,"public_excerpts":extracts,"preview":preview,
        "candidate_revision":receipt.revision,"diff":receipt.diff,"authority":"advisory"}}),
    )
}

fn map_error(e: String) -> &'static str {
    if e == "revision mismatch" {
        return "stale";
    }
    if e.contains("limit") || e.contains("budget") {
        limits::note(e);
    }
    "invalid"
}
