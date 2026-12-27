//! On-demand definitions index for the graph-free source search.
//!
//! Definitions are extracted with the workspace's language indexers (Ruff for
//! Python, Oxc for TypeScript/JavaScript, `ra_ap_syntax` for Rust and
//! tree-sitter for PHP). Only files the content search already matched are
//! parsed, and each result is cached under the host cache directory (never
//! inside the repository), keyed by the canonical repository path and
//! invalidated by modification time, size and the parsed content digest. The index therefore
//! fills in as Explore is used and is reused by every later call.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use aethyme_graph_indexer::{IndexedFile, IndexerContext, LanguageRegistry, default_registry};
use aethyme_graph_schema::{File, Node};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod cache_io;
mod keywords;
mod languages;
mod locations;
mod lookup;
mod refresh;
#[cfg(test)]
use cache_io::encode;
use cache_io::{load, store};
use keywords::keyword_definitions;
pub(super) use keywords::line_definition;
pub(super) use languages::supports;
use languages::{parser_language, registry};
use locations::definition_of;
pub(super) use locations::{default_location, location_under};
pub(super) use refresh::refresh_use;

const CACHE_SCHEMA_VERSION: u32 = 2;
/// Larger sources are still content-searched, only not parsed.
const MAX_PARSE_BYTES: u64 = 512 * 1024;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Definition {
    pub name: String,
    pub kind: String,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFile {
    content_hash: [u8; 32],
    mtime_ns: u128,
    size: u64,
    definitions: Vec<Definition>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    schema_version: u32,
    engine_version: String,
    files: HashMap<String, CachedFile>,
}

/// Per-file stamp used for invalidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    pub mtime_ns: u128,
    pub size: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub(super) struct IndexStats {
    pub cached_files: usize,
    pub hits: usize,
    pub parsed: usize,
    pub persisted: bool,
}

pub(super) struct SymbolIndex {
    location: Option<PathBuf>,
    context: Option<IndexerContext>,
    loaded: HashMap<String, CachedFile>,
    updates: Mutex<HashMap<String, CachedFile>>,
    hits: std::sync::atomic::AtomicUsize,
}

/// A cache hit rewrites nothing, so the file's modification time would stop
/// at the last parse and the host cache sweep (which removes an index
/// unmodified for 24 hours) would delete an index in daily use. Mark it used,
/// at most once an hour. Best effort.
const USE_REFRESH_AFTER: std::time::Duration = std::time::Duration::from_secs(3600);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_budget_includes_the_header_and_accepts_exact_fit() {
        let cache = CacheFile::default();
        let size = bincode::serialized_size(&cache).unwrap();
        assert!(encode(&cache, size - 1).is_err());
        let bytes = encode(&cache, size).unwrap();
        assert_eq!(bytes, bincode::serialize(&cache).unwrap());
    }

    fn stamp(size: u64) -> Stamp {
        Stamp { mtime_ns: 7, size }
    }

    #[test]
    fn extracts_definitions_across_languages() {
        let root = tempfile::tempdir().unwrap();
        let index = SymbolIndex::open(&root.path().canonicalize().unwrap(), None);
        let python = "class TokenStore:\n    def load_token(self):\n        return 1\n";
        let names = index
            .definitions("app/store.py", stamp(python.len() as u64), python)
            .into_iter()
            .map(|definition| (definition.name, definition.kind, definition.start_line))
            .collect::<Vec<_>>();
        assert!(names.contains(&("TokenStore".into(), "class".into(), 1)));
        assert!(names.contains(&("load_token".into(), "method".into(), 2)));

        let rust = "pub struct Cache;\nimpl Cache {\n    pub fn evict_stale(&self) {}\n}\n";
        let names = index
            .definitions("src/cache.rs", stamp(rust.len() as u64), rust)
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        assert!(names.contains(&"Cache".to_string()));
        assert!(names.contains(&"evict_stale".to_string()));

        let script = "export function retryWithBackoff(n) { return n; }\n";
        let names = index
            .definitions("web/retry.js", stamp(script.len() as u64), script)
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["retryWithBackoff"]);
        let typescript = "export class SessionStore {\n  refreshAccessToken(): void {}\n}\n";
        let names = index
            .definitions("app/session.ts", stamp(typescript.len() as u64), typescript)
            .into_iter()
            .map(|definition| (definition.name, definition.kind, definition.start_line))
            .collect::<Vec<_>>();
        assert!(
            names.contains(&("refreshAccessToken".into(), "method".into(), 2)),
            "{names:?}"
        );
        // Export-wrapped declarations come from the TypeScript indexer itself,
        // with their original line numbers.
        let exported = "import { x } from './x';\n\
                        export default class Loader {\n  load(): void {}\n}\n\
                        export async function fetchToken(): Promise<void> {}\n\
                        export interface TokenShape { id: string }\n";
        let names = index
            .definitions("app/loader.ts", stamp(exported.len() as u64), exported)
            .into_iter()
            .map(|definition| (definition.name, definition.start_line))
            .collect::<Vec<_>>();
        for expected in [
            ("Loader", 2),
            ("load", 3),
            ("fetchToken", 5),
            ("TokenShape", 6),
        ] {
            assert!(
                names.contains(&(expected.0.to_string(), expected.1)),
                "{expected:?} missing from {names:?}"
            );
        }
        let go = "package q\n\nfunc (q *Queue) Drain() error {\n\treturn nil\n}\n";
        let names = index
            .definitions("q/queue.go", stamp(go.len() as u64), go)
            .into_iter()
            .map(|definition| (definition.name, definition.start_line))
            .collect::<Vec<_>>();
        assert_eq!(names, [("Drain".to_string(), 3)]);
        assert!(index.definitions("notes.md", stamp(3), "# x").is_empty());
    }

    #[test]
    fn keyword_definitions_name_the_defined_symbol() {
        for (line, expected) in [
            ("pub fn load(x: u8) {", Some(("function", "load"))),
            ("def load(self):", Some(("function", "load"))),
            (
                "export default function load() {",
                Some(("function", "load")),
            ),
            ("  async def load():", Some(("function", "load"))),
            ("class Loader:", Some(("class", "Loader"))),
            (
                "func (s *Server) Load() error {",
                Some(("function", "Load")),
            ),
            ("pub(crate) struct Loader;", Some(("struct", "Loader"))),
            (
                "export const MAX_RETRIES = 3;",
                Some(("variable", "MAX_RETRIES")),
            ),
            ("load(x)", None),
            ("return load", None),
            ("// fn in a comment", None),
            ("let x = load();", None),
            ("const run = function () {", Some(("variable", "run"))),
            ("module.exports = load;", None),
        ] {
            assert_eq!(line_definition(line), expected, "{line}");
        }
    }

    #[test]
    fn a_cache_hit_refreshes_an_hour_old_file_and_not_a_young_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.bin");
        std::fs::write(&path, b"x").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 3600);
        std::fs::File::open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        refresh_use(&path);
        let refreshed = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(refreshed.elapsed().unwrap() < std::time::Duration::from_secs(600));
        // Young: left alone.
        let young = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::open(&path)
            .unwrap()
            .set_modified(young)
            .unwrap();
        refresh_use(&path);
        let after = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(after.elapsed().unwrap() >= std::time::Duration::from_secs(590));
    }

    #[test]
    fn cache_persists_outside_the_repository_and_invalidates_by_stamp() {
        let root = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let location = location_under(host.path(), &canonical);
        let source = "def load_token():\n    pass\n";

        let index = SymbolIndex::open(&canonical, Some(location.clone()));
        assert_eq!(
            index
                .definitions("a.py", stamp(source.len() as u64), source)
                .len(),
            1
        );
        let stats = index.finish(None);
        assert_eq!((stats.parsed, stats.hits), (1, 0));
        assert!(stats.persisted && location.is_file());
        assert!(!location.starts_with(&canonical));

        let index = SymbolIndex::open(&canonical, Some(location.clone()));
        assert_eq!(
            index
                .definitions("a.py", stamp(source.len() as u64), source)
                .len(),
            1
        );
        let stats = index.finish(None);
        assert_eq!((stats.parsed, stats.hits), (0, 1));

        // A same-size edit with preserved mtime must invalidate the entry.
        let replacement = source.replace("load_token", "read_token");
        assert_eq!(source.len(), replacement.len());
        let index = SymbolIndex::open(&canonical, Some(location.clone()));
        assert_eq!(
            index.definitions("a.py", stamp(source.len() as u64), &replacement)[0].name,
            "read_token"
        );
        assert!(index.finish(None).persisted);
        let index = SymbolIndex::open(&canonical, Some(location.clone()));
        assert_eq!(
            index.definitions("a.py", stamp(source.len() as u64), &replacement)[0].name,
            "read_token"
        );
        assert_eq!(index.finish(None).hits, 1);

        // A changed stamp re-parses. `location` is not read after this point,
        // so the final open can take it.
        let index = SymbolIndex::open(&canonical, Some(location));
        let changed = "x = 1\n";
        assert!(
            index
                .definitions("a.py", stamp(changed.len() as u64), changed)
                .iter()
                .all(|definition| definition.name != "read_token")
        );
        let seen = std::collections::HashSet::from(["a.py".to_string()]);
        assert_eq!(index.finish(Some(&seen)).parsed, 1);
    }
}
