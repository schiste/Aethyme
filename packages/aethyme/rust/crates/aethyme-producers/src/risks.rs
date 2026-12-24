//! Risk overlay producer.
//!
//! Synthesizes the repo's risk plane — a sorted, de-duplicated list
//! of [`RiskFlag`]s flagging files that touch sensitive surfaces
//! (auth, secrets, migrations, ...), files that are shared core
//! (high import in-degree), and files containing destructively-named
//! functions. Replaces the engine's `passes/overlays.rs::detect_risks`
//! as part of the Phase 4.7 Variant C1 cutover
//! (`docs/architecture/phase4-7-c1-cutover.md`).
//!
//! ## The first fragment-reading producer
//!
//! Unlike [`StructureProducer`](crate::StructureProducer),
//! [`ConfigsProducer`](crate::ConfigsProducer),
//! [`DocsProducer`](crate::DocsProducer), and
//! [`PackageProducer`](crate::PackageProducer) — which classify only
//! the [`RepoView`](crate::RepoView)'s flat file listing — this
//! producer reads the *linked graph* off the store. Two of its three
//! risk sources need facts that only exist after linking:
//!
//! - **`path_risks`** comes from the [`RepoView`] file paths, same as
//!   the path-classification producers.
//! - **`shared_core_risks`** counts distinct importers per file by
//!   walking `Imports` edges across every fragment.
//! - **`destructive_risks`** scans function-node names for
//!   destructive verbs, grouped by the file each fragment belongs to.
//!
//! ## Two independent extraction pipelines — why risk facts are scoped
//!
//! The engine derives risks from its own `RepositoryMap`; this
//! producer derives them from the `aethyme-graph-indexer` fragment
//! store. These are **independent extraction pipelines** that need
//! not agree on the exact symbol/import sets they recover. The
//! path-derived subset (Auth / Permissions / Secrets / Migrations /
//! Infra / Billing) is intentionally kept byte-for-byte with the old
//! predicate, while `SharedCore` and `Destructive` are pinned by
//! `tests/risks_determinism.rs` plus the hand-built-fragment unit
//! tests at the bottom of this file.
//!
//! ## What this producer drops vs. the engine's pass
//!
//! `passes/overlays.rs` also exposes `graph_annotations`, which
//! re-projects risks (and docs/configs/entrypoints) into
//! `GraphAnnotation`s keyed by `NodeId`. That projection is an engine
//! concern bound to the `RepositoryMap` id scheme; the producer emits
//! the risk *facts* and leaves annotation assembly to a later layer.
//!
//! ## Thresholds & patterns — ported verbatim
//!
//! The shared-core thresholds and destructive verb list are copied
//! byte-for-byte from the engine pass so a future reader can diff the
//! two and see they match:
//!
//! - `SHARED_CORE_HIGH_THRESHOLD = 5` → in-degree ≥ 5 is `Medium`
//!   ("shared core").
//! - `SHARED_CORE_LOW_THRESHOLD = 3` → in-degree ≥ 3 (but < 5) is
//!   `Low` ("moderate coupling"); below 3 emits nothing.
//! - `DESTRUCTIVE_PATTERNS = [delete, drop, destroy, remove,
//!   truncate, reset, purge, wipe]`.
//!
//! ## Producer-local risk types
//!
//! The engine's `RiskArea` / `RiskLevel` / `RiskFlag` are *model*
//! types, not `aethyme-graph-schema` types — there is nothing in the
//! schema to reuse. We mirror them here with identical field order
//! (`scope, area, level, reason`) and identical enum-variant order,
//! because `detect_risks` ends in `.sort().dedup()` and the derived
//! [`Ord`] is what makes the on-disk bytes canonical. Reordering a
//! variant would silently change the sort and break determinism.
//!
//! ## Determinism
//!
//! Per `docs/architecture/graph-schema.md §5.4`, on-disk bytes must
//! be reproducible. `produce` collects all flags, then `sort` +
//! `dedup`s the vec — exactly mirroring `detect_risks` — so the
//! bincode encoding is stable regardless of `HashMap` iteration order
//! inside `shared_core_risks` / `destructive_risks`.

use aethyme_graph_storage::OverlayFragment;
use serde::{Deserialize, Serialize};

use crate::{OverlayProducer, ProducerCtx, ProducerError};

mod flags;
mod graph;
mod paths;
pub use flags::{RiskArea, RiskFlag, RiskLevel};
use graph::{destructive_risks, read_all_fragments, shared_core_risks};
use paths::path_risks;

#[cfg(test)]
mod tests;

/// The payload of the `risks` overlay.
///
/// Single field — a sorted, de-duplicated list of [`RiskFlag`]s. The
/// `sort` + `dedup` in [`RisksProducer::produce`] is what makes the
/// bincode encoding deterministic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RisksOverlay {
    /// Every risk flag detected in the repo, sorted and de-duplicated
    /// for deterministic bincode encoding.
    pub risks: Vec<RiskFlag>,
}

/// Zero-sized handle that implements [`OverlayProducer`] for the
/// risks overlay. Stateless on purpose — see the analogous note on
/// [`DocsProducer`](crate::DocsProducer).
pub struct RisksProducer;

impl OverlayProducer for RisksProducer {
    type Payload = RisksOverlay;

    fn kind(&self) -> &'static str {
        "risks"
    }

    fn producer_version(&self) -> &'static str {
        "risks/0.1.0"
    }

    fn produce(
        &self,
        ctx: &ProducerCtx<'_>,
    ) -> Result<OverlayFragment<Self::Payload>, ProducerError> {
        let view = ctx.repo_view()?;

        // Source 1: path-based flags from the flat file listing.
        let mut risks: Vec<RiskFlag> = Vec::new();
        for file in view.files() {
            risks.extend(path_risks(&file.path));
        }

        // Sources 2 & 3 read the linked graph off the store.
        let fragments = read_all_fragments(ctx.store)?;
        risks.extend(shared_core_risks(&fragments));
        risks.extend(destructive_risks(&fragments));

        // Canonical ordering. `RiskFlag`'s derived `Ord` (scope,
        // area, level, reason) gives a total order; `dedup` after a
        // sort collapses the duplicates the engine also collapses.
        risks.sort();
        risks.dedup();

        let payload = RisksOverlay { risks };

        OverlayFragment::new(self.kind(), self.producer_version(), payload)
            .map_err(ProducerError::from)
    }
}
