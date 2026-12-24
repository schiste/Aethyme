//! The main-branch import/test/doc map: its data model, the per-repository
//! generation store in the host cache, and the read-only queries.
//!
//! The map is file-level only. It is built from Git objects at the default
//! branch's tracking ref (never from a working tree), stored once per
//! repository under `<host cache>/main-graphs/<repository-uuid>/`, and read by
//! every worktree. Only the builder (in `aethyme-broker`) writes through
//! [`publish_generation`]; readers use [`MainGraph::resolve_root`] and
//! [`MainGraph::import_map`].
//!
//! ```text
//! main-graphs/<uuid>/
//!   CURRENT                  one line: "gen-<sha40>-s<schema>", replaced by rename(2)
//!   gen-<sha40>-s1/
//!     meta.json              commit, build facts, per-language coverage
//!     imports.bin            the compact columnar [`ImportMap`] (see `import_map_codec`)
//!   gen-<previous>/          kept so an in-flight reader never loses its generation
//!   build.lock               builder lifecycle lock
//!   last-used                mtime touched by readers (at most once a minute)
//! ```
//!
//! The resolver and extractor live in `aethyme-graph-indexer::import_map`;
//! this crate owns only the format, so the dependency direction stays
//! `indexer -> storage`.

use std::path::PathBuf;
use std::time::Duration;

mod answer;
mod derived;
mod generations;
mod index;
mod map;
mod meta;
mod model;
mod publish;
mod reader;
mod related;
mod root;
mod scope;
mod siblings;

pub use answer::{MAX_RELATED_PER_LIST, Related, RelatedHit, ScopeWide, reached_rank, reason_rank};
pub use meta::{LanguageCoverage, MainGraphError, MainGraphMeta};
pub use model::{EdgeKind, FileClass, ImportMap, Lang, MapFile, RawRef};
pub use publish::{Published, generation_count, publish_generation};
pub use root::{host_cache_base, main_graph_root};
pub use scope::scope_wide_kind;

#[cfg(test)]
mod tests;

/// Bumped when the on-disk layout of [`ImportMap`] changes. A map written
/// under another schema is never read; the next build replaces it.
pub const MAIN_GRAPH_SCHEMA_VERSION: u32 = 4;
/// Environment override for the `main-graphs` root, for tests and ephemeral CI
/// builds. When set, the repository UUID is not appended.
pub const MAIN_GRAPH_DIR_ENV: &str = "AETHYME_MAIN_GRAPH_DIR";
/// Directory name under the host cache.
pub const MAIN_GRAPHS_DIR: &str = "main-graphs";
const CURRENT_FILE: &str = "CURRENT";
const META_FILE: &str = "meta.json";
const MAP_FILE: &str = "imports.bin";
const LAST_USED_FILE: &str = "last-used";
/// Generations kept after a swap: the new current and the one it replaced.
pub const GENERATIONS_KEPT: usize = 2;
/// A reader refreshes `last-used` at most this often.
const LAST_USED_REFRESH: Duration = Duration::from_secs(60);
/// A leftover `tmp-*` directory older than this is a dead builder's.
const STALE_TMP: Duration = Duration::from_secs(3600);
/// An `imports.bin` above this is refused rather than allocated.
const MAX_MAP_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum barrel chain followed when looking through re-exports.
const BARREL_DEPTH: usize = 8;

/// Most import hops followed from a direct importer to a test.
const MAX_TRANSITIVE_HOPS: usize = 16;

/// Most files one query walks while looking for tests, so a hub file stays
/// inside the push deadline.
const MAX_TRANSITIVE_VISITS: usize = 50_000;

/// The reverse index of a map. Cheap to build (one pass over the edges).
pub struct ImportQuery<'a> {
    map: &'a ImportMap,
    /// For each file, the files that reference it and how.
    inbound: Vec<Vec<(u32, EdgeKind)>>,
    /// For each file, how many distinct data files it names in string
    /// literals: how wide a reader it is.
    data_reads: Vec<u32>,
}

/// A resolved generation: where it lives and what it says about itself.
#[derive(Debug, Clone)]
pub struct MainGraph {
    pub dir: PathBuf,
    pub meta: MainGraphMeta,
}
