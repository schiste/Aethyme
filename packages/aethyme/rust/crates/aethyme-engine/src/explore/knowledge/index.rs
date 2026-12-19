//! Trusted local documents only. The disposable index contains postings,
//! never excerpts. Every citation is extracted again from live source.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
mod cache;
mod refresh;
mod schema;
mod select;
#[cfg(test)]
mod tests;
const MAX_DOCUMENTS: usize = 1024;
const MAX_CANDIDATES: usize = 8;
const _: () = assert!(MAX_CANDIDATES <= 12 && MAX_DOCUMENTS <= 1024);

#[derive(Default, serde::Serialize)]
pub(super) struct Stats {
    pub tracked_only: bool,
    pub checked: usize,
    pub reused: usize,
    pub shared: usize,
    pub built: usize,
    pub refresh_bytes: u64,
    pub refresh_us: u128,
    pub query_us: u128,
    pub partial: bool,
    pub fallback: bool,
    pub candidates: usize,
    pub parse_us: u128,
    pub listing_us: u128,
}

pub(super) fn collect(
    root: &Path,
    c: &mut Catalog,
    q: &str,
    deadline: Instant,
    stats: &mut Stats,
) -> Option<()> {
    let _span = span("knowledge_index");
    let base = root.canonicalize().ok()?;
    stats.tracked_only = std::env::var("AETHYME_KNOWLEDGE_K4_INDEX").as_deref() == Ok("tracked");
    let start = Instant::now();
    let (mut paths, incomplete) = {
        let _span = span("knowledge_listing");
        super::super::source_fallback::document_paths(&base, deadline, stats.tracked_only)
    };
    stats.listing_us = start.elapsed().as_micros();
    paths.retain(|p| {
        [".md", ".mdx", ".rst", ".txt"]
            .iter()
            .any(|e| p.ends_with(e))
            && native_scan::eligible(p, &c.excluded)
    });
    if paths.is_empty() || paths.len() > MAX_DOCUMENTS {
        return None;
    }
    let mut db = cache::open(&base, deadline)?;
    let now = Instant::now();
    let active = refresh::sync(
        &mut db,
        &base,
        &paths,
        deadline
            .checked_sub(Duration::from_millis(650))
            .unwrap_or(deadline),
        stats,
    )
    .ok()?;
    stats.refresh_us = now.elapsed().as_micros();
    stats.partial = incomplete || active.len() != paths.len();
    let now = Instant::now();
    let hits = select::best(&db, &active, q).ok()?;
    stats.query_us = now.elapsed().as_micros();
    stats.candidates = hits.len();
    let now = Instant::now();
    let mut scan = native_scan::Scan {
        indexed: true,
        eligible: paths.len(),
        listing_incomplete: incomplete,
        history_unavailable: true,
        ..Default::default()
    };
    let _span = span("knowledge_sections");
    for hit in hits {
        if Instant::now() >= deadline {
            scan.timed_out = true;
            break;
        }
        if let Some(text) = scan.read(&base, hit.path) {
            let digest = Sha256::new()
                .chain_update(hit.path)
                .chain_update([0])
                .chain_update(&text)
                .finalize();
            if digest[..] == hit.digest {
                select::hydrate(c, &mut scan, hit, &text);
            } else {
                stats.partial = true;
                scan.unreadable += 1;
            }
        }
    }
    stats.parse_us = now.elapsed().as_micros();
    scan.unvisited = paths.len().saturating_sub(scan.files_read);
    c.skipped = scan.unvisited;
    c.incomplete = true; // scoped document retrieval deliberately omits code and history
    c.scan = scan;
    Some(())
}
