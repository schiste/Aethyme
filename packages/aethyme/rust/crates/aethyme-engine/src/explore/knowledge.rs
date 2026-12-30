//! Bounded, read-only K4 projection. Optional local postings are disposable.
use crate::phase_spans::span;
use aethyme_graph_storage::knowledge::{self as store, Snapshot};
use aethyme_producers::native::Item;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};
mod drift;
pub(crate) mod freshness;
mod index;
pub(crate) use index::batch::run as search_batch;
pub(crate) use index::brief::project as brief_search;
mod lexical;
mod local;
mod native_scan;
#[cfg(test)]
mod performance_tests;
mod project;
mod rank;
pub(crate) use rank::automatic::run as automatic;
pub mod replay;
mod second;
#[cfg(test)]
mod scan_tests;
#[cfg(test)]
mod tests;
mod walk;
mod window;

struct Fact {
    item: Item,
    revision: String,
    language: String,
    origin: &'static str,
    state: &'static str,
    authoritative: bool,
    aliases: BTreeSet<String>,
}

#[derive(Default)]
struct Catalog {
    facts: Vec<Fact>,
    skipped: usize,
    scan: native_scan::Scan,
    incomplete: bool,
    commits: usize,
    excluded: BTreeSet<String>,
    /// The next best section of a document the index answered from.
    seconds: BTreeMap<String, second::Section>,
}

pub(crate) use project::public_ids;

/// Safe for remote projection. Never opens native files or history.
pub fn query(root: &Path, request: &str, operation: &str, limit: usize) -> Result<Value, String> {
    run(root, request, operation, limit, false)
}

pub(crate) fn run(
    root: &Path,
    request: &str,
    operation: &str,
    limit: usize,
    native: bool,
) -> Result<Value, String> {
    run_pinned(root, request, operation, limit, native, None)?
        .ok_or_else(|| "missing unpinned result".to_string())
}

/// A revision mismatch returns no view. Check against the same snapshot used
/// for projection, before constructing the catalog or opening any local inputs.
pub(crate) fn run_pinned(
    root: &Path,
    request: &str,
    operation: &str,
    limit: usize,
    native: bool,
    expected: Option<&str>,
) -> Result<Option<Value>, String> {
    if !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K4", root) {
        return Err("knowledge unavailable".into());
    }
    if request.trim().is_empty()
        || request.len() > 2048
        || !(1..=32).contains(&limit)
        || !matches!(
            operation,
            "why" | "search" | "impact" | "neighborhood" | "reading-list" | "read" | "drift"
        )
    {
        return Err("invalid knowledge query".into());
    }
    let started = Instant::now();
    let snapshot = {
        let _span = span("knowledge_snapshot");
        drop(store::take_timings());
        let loaded = store::load_served(root);
        crate::phase_spans::stored::catalogue();
        loaded.map_err(|_| "invalid snapshot, verify or rebuild".to_string())?
    };
    if expected.is_some_and(|revision| revision != snapshot.revision) {
        return Ok(None);
    }
    let mut catalog = project::visible(&snapshot);
    let mut stats = index::Stats::default();
    let indexed = native
        && operation == "search"
        && matches!(
            std::env::var("AETHYME_KNOWLEDGE_K4_INDEX").as_deref(),
            Ok("1" | "tracked")
        );
    if indexed {
        stats.fallback = index::collect(
            root,
            &mut catalog,
            request,
            started + Duration::from_secs(2),
            &mut stats,
        )
        .is_none();
    }
    if stats.fallback && stats.tracked_only {
        catalog.incomplete = true;
        catalog.scan.listing_incomplete = true;
        catalog.scan.history_unavailable = true;
    } else if native && (!indexed || stats.fallback) {
        local::collect(
            root,
            &mut catalog,
            request,
            operation,
            started + Duration::from_secs(2),
        );
    }
    let mut output = if operation == "drift" {
        drift::assess(&catalog, request, limit)
    } else {
        rank::search(&catalog, request, operation, limit)
    };
    freshness::check(root, &snapshot, &mut output);
    output["schema_version"] = json!(1);
    output["operation"] = json!(operation);
    output["revision"] = json!(snapshot.revision);
    if native {
        output["discovery"] = project::diagnostics(&catalog);
    }
    output["advisory_only"] = json!(true);
    output["observability"] = json!({"samples":catalog.facts.len(),"omitted_inputs":catalog.skipped,"incomplete":catalog.incomplete,"commits":catalog.commits,"duration_us":started.elapsed().as_micros(),"cache":"none","graph":"unverified","judged_recall":null});
    if native {
        output["observability"]["native_scan"] = json!(catalog.scan);
    }
    if indexed {
        output["observability"]["cache"] = json!(if stats.fallback && stats.tracked_only {
            "unavailable"
        } else if stats.fallback {
            "fallback"
        } else {
            "documents_v1"
        });
        output["observability"]["document_index"] = json!(stats);
    }
    Ok(Some(output))
}
pub mod collections;
pub mod maintenance;

pub(crate) fn health(snapshot: &Snapshot) -> Value {
    let catalog = project::visible(snapshot);
    let mut ids = BTreeSet::new();
    let mut current = 0usize;
    let mut archived = 0usize;
    let mut disputed = 0usize;
    let (mut pinned, mut drafts, mut advisory) = (0usize, 0usize, 0usize);
    let mut by_kind = BTreeMap::<String, usize>::new();
    let mut homes = BTreeSet::new();
    for fact in &catalog.facts {
        if !ids.insert(&fact.item.id) {
            continue;
        }
        // Count only projected resources, once across all editions. A source
        // pin is provenance, never proof that the excerpt is still current.
        let entry = &snapshot.entries[&fact.item.id];
        pinned += usize::from(entry.node.source.is_some());
        if let Some(home) = &entry.node.home {
            homes.insert(home);
        }
        if let Some(resource) = &entry.resource {
            use aethyme_graph_schema::knowledge::profiles::{Authority, Editorial};
            drafts += usize::from(resource.lifecycle.editorial == Editorial::Draft);
            advisory += usize::from(resource.lifecycle.authority == Authority::Advisory);
        }
        *by_kind
            .entry(format!("{:?}", entry.node.kind).to_ascii_lowercase())
            .or_default() += 1;
        if fact.item.historical {
            archived += 1;
        } else if fact.item.fields.contains_key("gap") {
            disputed += 1;
        } else if fact.authoritative {
            current += 1;
        }
    }
    let samples = ids.len();
    let unknown = samples - current - archived - disputed;
    let mut reasons = Vec::new();
    if samples == 0 {
        reasons.push("empty_public_view");
    }
    if unknown > 0 {
        reasons.push("authority_or_source_unknown");
    }
    if disputed > 0 {
        reasons.push("implementation_or_evidence_gap");
    }
    let coverage = (samples > 0).then(|| (samples - unknown) as f64 / samples as f64);
    json!({"inventory":{"source_pinned":pinned,"unlocated":samples-pinned,"draft":drafts,"advisory":advisory,"by_kind":by_kind,"populated_domains":homes.len()},"samples":samples,"current":current,"archived":archived,"unknown":unknown,"disputed":disputed,"coverage":coverage,"reasons":reasons})
}
