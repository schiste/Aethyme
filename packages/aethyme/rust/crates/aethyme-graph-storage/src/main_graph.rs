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

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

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

/// How a file refers to another file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    /// `import x from`, `require()`, Python `import` / `from ... import`.
    Import,
    /// `import type`, `export type ... from`.
    TypeImport,
    /// `import("./x")`.
    Dynamic,
    /// `vi.mock`, `jest.mock`, `vi.importActual` and friends.
    Mock,
    /// `export ... from`, `export *`, or an imported binding that is exported again.
    Reexport,
    /// A Markdown link or backticked repository path.
    DocLink,
    /// A function-local Python import (indented, not at module level).
    PyLocal,
    /// A string literal in code naming a tracked data file (`readFileSync`,
    /// `new URL('./x.json', import.meta.url)`, Python `open(...)`). It is an
    /// edge only when the literal resolves to a tracked file; unresolved ones
    /// are kept without targets so an overlay can resolve them later.
    DataRef,
}

/// Coarse role of a file in the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileClass {
    Source,
    Test,
    Doc,
    Config,
    Other,
}

/// The languages the extractor understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Lang {
    TypeScript,
    JavaScript,
    Python,
    Markdown,
    Rust,
    Php,
    /// Present in the tree but not parsed.
    Unparsed,
}

impl Lang {
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::TypeScript => "typescript",
            Lang::JavaScript => "javascript",
            Lang::Python => "python",
            Lang::Markdown => "markdown",
            Lang::Rust => "rust",
            Lang::Php => "php",
            Lang::Unparsed => "unparsed",
        }
    }
}

/// One reference found in a file, with what it resolved to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawRef {
    pub kind: EdgeKind,
    /// The specifier as written (`./x`, `@/lib/y`, `.pkg.mod`, `docs/a.md`).
    pub spec: String,
    /// Python `from <spec> import <names>`; empty elsewhere.
    pub names: Vec<String>,
    /// File indexes this resolved to; empty when it is external or unresolved.
    pub targets: Vec<u32>,
}

/// One tracked file of the commit the map describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapFile {
    pub path: String,
    pub class: FileClass,
    pub lang: Lang,
    /// Blob object id; all zero for files that are not parsed.
    pub oid: [u8; 20],
    pub refs: Vec<RawRef>,
}

/// The whole map: every tracked path of one commit, plus what the parsed files
/// refer to. Files are sorted by path; `RawRef::targets` index into `files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportMap {
    pub schema: u32,
    /// Digest of the resolution inputs (tsconfig, package.json, Python root
    /// markers). A change forces a full re-extraction.
    pub config_fingerprint: String,
    pub files: Vec<MapFile>,
    /// The `tsconfig*.json`, `jsconfig*.json` and `package.json` blobs the map
    /// was resolved with, by path. A push reads them from here instead of
    /// asking Git for them again: an overlay is only applied when none of them
    /// differs from the map's commit, so these are also the pushed commit's.
    #[serde(default)]
    pub config_blobs: Vec<(String, Vec<u8>)>,
}

impl ImportMap {
    pub fn empty() -> Self {
        Self {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            files: Vec::new(),
            config_blobs: Vec::new(),
        }
    }

    pub fn file_index(&self, path: &str) -> Option<usize> {
        self.files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .ok()
    }

    pub fn edge_count(&self) -> usize {
        self.files
            .iter()
            .flat_map(|file| &file.refs)
            .map(|reference| reference.targets.len())
            .sum()
    }

    /// Local-looking references that resolved to nothing.
    pub fn unresolved_local_count(&self) -> usize {
        self.files
            .iter()
            .flat_map(|file| &file.refs)
            .filter(|reference| {
                reference.targets.is_empty()
                    && reference.kind != EdgeKind::DataRef
                    && looks_local(&reference.spec)
            })
            .count()
    }

    pub fn encode(&self) -> Result<Vec<u8>, MainGraphError> {
        crate::import_map_codec::encode(self)
    }

    /// Decode a map written by [`ImportMap::encode`]; any other layout or
    /// schema is an error, so the caller rebuilds rather than misreads.
    pub fn decode(bytes: &[u8]) -> Result<Self, MainGraphError> {
        crate::import_map_codec::decode(bytes)
    }

    /// Build the reverse index used by [`Related`] queries.
    pub fn query(&self) -> ImportQuery<'_> {
        ImportQuery::new(self)
    }
}

fn looks_local(spec: &str) -> bool {
    spec.starts_with('.') || spec.starts_with("@/") || spec.starts_with("~/")
}

/// What `graph related` answers for one path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Related {
    pub path: String,
    /// False when the path is not in the map (new since the map, or not tracked).
    pub known: bool,
    pub language: Option<String>,
    /// Nearest first, at most [`MAX_RELATED_PER_LIST`].
    pub importers: Vec<RelatedHit>,
    /// Nearest first, at most [`MAX_RELATED_PER_LIST`].
    pub tests: Vec<RelatedHit>,
    pub docs: Vec<RelatedHit>,
    /// Before the cap: how many importers, tests and docs there are.
    #[serde(default)]
    pub importers_total: usize,
    #[serde(default)]
    pub tests_total: usize,
    #[serde(default)]
    pub docs_total: usize,
    /// True when any list above was cut at [`MAX_RELATED_PER_LIST`].
    #[serde(default)]
    pub truncated: bool,
    /// Set when this file configures a whole directory of tests or builds, so
    /// a change to it may affect everything under `scope`. The tests are not
    /// listed: `tests_in_scope` counts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_wide: Option<ScopeWide>,
}

/// Import distance of a [`RelatedHit::reason`]: smaller is nearer.
pub fn reason_rank(reason: &str) -> u8 {
    match reason {
        "direct" => 0,
        "data" => 1,
        "mock" => 2,
        "sibling" => 3,
        "barrel" => 4,
        "two_hop" => 5,
        _ => 6,
    }
}

/// Most entries of one list (importers, tests, docs) an answer carries.
pub const MAX_RELATED_PER_LIST: usize = 1000;

/// A file whose change can reach everything under a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeWide {
    /// The configuration file.
    pub file: String,
    /// The directory it governs; `.` for the repository root.
    pub scope: String,
    /// `package_manifest`, `lockfile`, `ts_config`, `build_or_test_config`,
    /// `python_test_config` or `python_dependencies`.
    pub kind: String,
    /// `javascript` or `python`: the language of the tests it governs.
    pub ecosystem: String,
    /// Test files of that language under `scope`, in the map.
    pub tests_in_scope: usize,
}

/// Kind and ecosystem of a configuration file that governs a directory.
pub fn scope_wide_kind(path: &str) -> Option<(&'static str, &'static str)> {
    let name = path.rsplit('/').next().unwrap_or(path);
    const JS: &str = "javascript";
    const PY: &str = "python";
    match name {
        "package.json" => return Some(("package_manifest", JS)),
        "package-lock.json"
        | "npm-shrinkwrap.json"
        | "pnpm-lock.yaml"
        | "yarn.lock"
        | "bun.lock" => return Some(("lockfile", JS)),
        "uv.lock" | "poetry.lock" | "Pipfile.lock" => return Some(("lockfile", PY)),
        "pyproject.toml" | "setup.cfg" | "pytest.ini" | "tox.ini" | "conftest.py" => {
            return Some(("python_test_config", PY));
        }
        "setup.py" => return Some(("python_dependencies", PY)),
        _ => {}
    }
    if name.starts_with("requirements") && name.ends_with(".txt") {
        return Some(("python_dependencies", PY));
    }
    if (name.starts_with("tsconfig") || name.starts_with("jsconfig")) && name.ends_with(".json") {
        return Some(("ts_config", JS));
    }
    if name.starts_with(".babelrc") || name.starts_with(".mocharc") {
        return Some(("build_or_test_config", JS));
    }
    const TOOLS: [&str; 13] = [
        "vite",
        "vitest",
        "jest",
        "babel",
        "webpack",
        "rollup",
        "rspack",
        "playwright",
        "cypress",
        "karma",
        "esbuild",
        "tsup",
        "mocha",
    ];
    let (tool, rest) = name.split_once('.')?;
    if !TOOLS.contains(&tool) {
        return None;
    }
    // `vitest.config.ts`, `vitest.admin.config.mjs`, `vitest.workspace.ts`.
    let stem = rest.rsplit_once('.').map_or(rest, |(stem, _)| stem);
    let configuration = stem == "config"
        || stem == "workspace"
        || stem.ends_with(".config")
        || stem.ends_with(".workspace");
    configuration.then_some(("build_or_test_config", JS))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedHit {
    pub path: String,
    /// Why it is listed: `direct`, `barrel`, `sibling`, `two_hop`, `transitive`, `mock`,
    /// `doc_link`.
    pub reason: String,
    /// For a barrel-transparent hit, the barrel it came through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// How the file was reached: `import` (an import-only path: imports,
    /// mocks, re-exports, naming siblings), `data` (it reads the queried data
    /// file itself) or `data_2hop` (it reaches a data-reading file by
    /// imports). A file reachable both ways is `import`. Docs are `import`.
    #[serde(default = "reached_import")]
    pub reached: String,
}

fn reached_import() -> String {
    "import".into()
}

/// Tier of a [`RelatedHit::reached`]: smaller is listed first.
pub fn reached_rank(reached: &str) -> u8 {
    match reached {
        "import" => 0,
        "data" => 1,
        _ => 2,
    }
}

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

impl<'a> ImportQuery<'a> {
    fn new(map: &'a ImportMap) -> Self {
        let mut inbound: Vec<Vec<(u32, EdgeKind)>> = vec![Vec::new(); map.files.len()];
        let mut data_reads = vec![0_u32; map.files.len()];
        for (source, file) in map.files.iter().enumerate() {
            let mut data_targets: HashSet<u32> = HashSet::new();
            for reference in &file.refs {
                for target in &reference.targets {
                    let list = &mut inbound[*target as usize];
                    let entry = (source as u32, reference.kind);
                    if !list.contains(&entry) {
                        list.push(entry);
                    }
                    if reference.kind == EdgeKind::DataRef {
                        data_targets.insert(*target);
                    }
                }
            }
            data_reads[source] = data_targets.len() as u32;
        }
        // A file that reads a data file and also imports the code is listed
        // by its import edge: data edges come last.
        for list in &mut inbound {
            list.sort_by_key(|(_, kind)| *kind == EdgeKind::DataRef);
        }
        Self {
            map,
            inbound,
            data_reads,
        }
    }

    pub fn map(&self) -> &ImportMap {
        self.map
    }

    fn class(&self, index: u32) -> FileClass {
        self.map.files[index as usize].class
    }

    fn path(&self, index: u32) -> &str {
        &self.map.files[index as usize].path
    }

    /// Importers, tests and docs of `path`, with barrels made transparent.
    pub fn related(&self, path: &str) -> Related {
        let Some(target) = self.map.file_index(path) else {
            return Related {
                path: path.to_string(),
                known: false,
                language: None,
                importers: Vec::new(),
                tests: Vec::new(),
                docs: Vec::new(),
                importers_total: 0,
                tests_total: 0,
                docs_total: 0,
                truncated: false,
                scope_wide: None,
            };
        };
        let target = target as u32;
        let language = self.map.files[target as usize].lang;

        // Code importers of `target`, directly and through barrels.
        let mut code: Vec<(u32, &'static str, Option<u32>)> = Vec::new();
        let mut test_hits: Vec<(u32, &'static str, Option<u32>)> = Vec::new();
        let mut docs: Vec<RelatedHit> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        seen.insert(target);
        // Barrels already followed: a file may import `current` through one
        // edge kind (a type-only re-export) and re-export it through another.
        let mut followed: HashSet<u32> = HashSet::new();
        // (file, via barrel, depth)
        let mut frontier: Vec<(u32, Option<u32>, usize)> = vec![(target, None, 0)];
        while let Some((current, via, depth)) = frontier.pop() {
            // Scripts and tests read manifests and tool configuration for
            // incidental reasons (a version, a path, a script name), so a
            // string literal naming one says little about what a change to it
            // affects. Those files are reported as `scope_wide` instead.
            let incidental_reads = scope_wide_kind(self.path(current)).is_some();
            for (source, kind) in &self.inbound[current as usize] {
                if incidental_reads && *kind == EdgeKind::DataRef {
                    continue;
                }
                let source = *source;
                match (self.class(source), kind) {
                    (FileClass::Doc, EdgeKind::DocLink) => {
                        if current == target && seen.insert(source) {
                            docs.push(RelatedHit {
                                path: self.path(source).to_string(),
                                reason: "doc_link".into(),
                                via: None,
                                reached: "import".into(),
                            });
                        }
                    }
                    (_, EdgeKind::DocLink) => {}
                    (FileClass::Test, kind) => {
                        if seen.insert(source) {
                            let reason = match (kind, via) {
                                (EdgeKind::DataRef, _) => "data",
                                (EdgeKind::Mock, _) => "mock",
                                (_, None) => "direct",
                                (_, Some(_)) => "barrel",
                            };
                            test_hits.push((source, reason, via));
                        }
                    }
                    (_, kind) => {
                        if seen.insert(source) {
                            let reason = match (kind, via) {
                                (EdgeKind::DataRef, _) => "data",
                                (_, Some(_)) => "barrel",
                                (_, None) => "direct",
                            };
                            code.push((source, reason, via));
                        }
                        // A file that re-exports what it imports lets its own
                        // importers reach `current`.
                        if *kind == EdgeKind::Reexport
                            && depth < BARREL_DEPTH
                            && followed.insert(source)
                        {
                            frontier.push((source, Some(source), depth + 1));
                        }
                    }
                }
            }
        }

        // Two hops: tests of the direct (non-barrel) code importers.
        // Import-reached importers first, so a test that is reachable both
        // ways is credited to the import path.
        let data_importers: HashSet<u32> = code
            .iter()
            .filter(|(_, reason, _)| *reason == "data")
            .map(|(index, _, _)| *index)
            .collect();
        let mut direct_code: Vec<u32> = code.iter().map(|(index, _, _)| *index).collect();
        direct_code.sort_by_key(|index| data_importers.contains(index));
        // One walk over every importer, nearest first. A test that imports a
        // reached file is `two_hop` when that file is a direct importer (or
        // re-exports one) and `transitive` beyond, the way a test runner's own
        // "related" selection follows imports to any depth.
        // Python stays at two hops: its importers beyond that are mostly
        // package hubs and `__init__` re-exports, which pytest's own impact
        // selection does not follow either (measured on replayed pull
        // requests: depth 3+ added tests with no CI selection).
        let max_hops = if language == Lang::Python {
            0
        } else {
            MAX_TRANSITIVE_HOPS
        };
        let mut walked: HashSet<u32> = HashSet::new();
        let mut visits = 0usize;
        for importer in direct_code {
            if !walked.insert(importer) {
                continue;
            }
            let mut inner: Vec<(u32, usize, usize)> = vec![(importer, 0, 0)];
            let mut cursor = 0;
            while cursor < inner.len() {
                let (current, hops, barrels) = inner[cursor];
                cursor += 1;
                visits += 1;
                if visits > MAX_TRANSITIVE_VISITS {
                    break;
                }
                for (source, kind) in &self.inbound[current as usize] {
                    if *kind == EdgeKind::DocLink {
                        continue;
                    }
                    if self.class(*source) == FileClass::Test {
                        if seen.insert(*source) {
                            let reason = if hops == 0 { "two_hop" } else { "transitive" };
                            test_hits.push((*source, reason, Some(importer)));
                        }
                    } else if *kind != EdgeKind::DataRef && !walked.contains(source) {
                        let reexport = *kind == EdgeKind::Reexport;
                        let (hops, barrels) = if reexport {
                            (hops, barrels + 1)
                        } else {
                            (hops + 1, barrels)
                        };
                        if barrels <= BARREL_DEPTH && hops <= max_hops && walked.insert(*source) {
                            inner.push((*source, hops, barrels));
                        }
                    }
                }
            }
        }

        // Naming-convention siblings: foo.ts <-> foo.test.ts, x.py <-> tests/test_x.py.
        for sibling in self.siblings(target) {
            if seen.insert(sibling) {
                test_hits.push((sibling, "sibling", None));
            }
        }

        let hit = |(index, reason, via): (u32, &'static str, Option<u32>)| RelatedHit {
            path: self.path(index).to_string(),
            reason: reason.to_string(),
            via: via.map(|barrel| self.path(barrel).to_string()),
            reached: match (reason, via) {
                ("data", _) => "data",
                ("two_hop" | "transitive", Some(importer))
                    if data_importers.contains(&importer) =>
                {
                    "data_2hop"
                }
                _ => "import",
            }
            .to_string(),
        };
        let rank = reason_rank;
        // Nearest first: import distance, then how much of the directory path
        // the file shares with the target, then the path for a stable order.
        let proximity = |candidate: &str| {
            std::cmp::Reverse(
                candidate
                    .split('/')
                    .zip(path.split('/'))
                    .take_while(|(a, b)| a == b)
                    .count(),
            )
        };
        // Two hops through a reader that names many data files say less than
        // through one that names a few: the wide reader is a registry, and
        // most of what imports it does not exercise this file.
        let breadth = |reason: &str, via: Option<u32>| -> u32 {
            match (reason, via) {
                ("two_hop", Some(reader)) => (1 + self.data_reads[reader as usize]).ilog2(),
                _ => 0,
            }
        };
        let order = |a: &(RelatedHit, u32), b: &(RelatedHit, u32)| {
            (
                reached_rank(&a.0.reached),
                rank(&a.0.reason),
                a.1,
                proximity(&a.0.path),
                &a.0.path,
            )
                .cmp(&(
                    reached_rank(&b.0.reached),
                    rank(&b.0.reason),
                    b.1,
                    proximity(&b.0.path),
                    &b.0.path,
                ))
        };
        let sorted = |hits: Vec<(u32, &'static str, Option<u32>)>| -> Vec<RelatedHit> {
            let mut keyed: Vec<(RelatedHit, u32)> = hits
                .into_iter()
                .map(|candidate| {
                    let width = breadth(candidate.1, candidate.2);
                    (hit(candidate), width)
                })
                .collect();
            keyed.sort_by(order);
            keyed.into_iter().map(|(hit, _)| hit).collect()
        };
        let mut importers: Vec<RelatedHit> = sorted(code);
        let mut tests: Vec<RelatedHit> = sorted(test_hits);
        docs.sort_by(|a, b| a.path.cmp(&b.path));
        let (importers_total, tests_total, docs_total) = (importers.len(), tests.len(), docs.len());
        importers.truncate(MAX_RELATED_PER_LIST);
        tests.truncate(MAX_RELATED_PER_LIST);
        docs.truncate(MAX_RELATED_PER_LIST);
        let truncated = importers_total > MAX_RELATED_PER_LIST
            || tests_total > MAX_RELATED_PER_LIST
            || docs_total > MAX_RELATED_PER_LIST;
        Related {
            path: path.to_string(),
            known: true,
            language: Some(language.as_str().to_string()),
            importers,
            tests,
            docs,
            importers_total,
            tests_total,
            docs_total,
            truncated,
            scope_wide: self.scope_wide(path),
        }
    }

    /// The directory a configuration file governs, with how many tests of its
    /// ecosystem live there. `None` for any other file.
    pub fn scope_wide(&self, path: &str) -> Option<ScopeWide> {
        let (kind, ecosystem) = scope_wide_kind(path)?;
        let scope = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let prefix = format!("{scope}/");
        let wanted = if ecosystem == "python" {
            Lang::Python
        } else {
            // TypeScript and JavaScript tests are governed alike.
            Lang::JavaScript
        };
        let tests_in_scope = self
            .map
            .files
            .iter()
            .filter(|file| file.class == FileClass::Test)
            .filter(|file| {
                (file.lang == wanted
                    || (wanted == Lang::JavaScript && file.lang == Lang::TypeScript))
                    && (scope.is_empty() || file.path.starts_with(&prefix))
            })
            .count();
        Some(ScopeWide {
            file: path.to_string(),
            scope: if scope.is_empty() {
                ".".into()
            } else {
                scope.into()
            },
            kind: kind.into(),
            ecosystem: ecosystem.into(),
            tests_in_scope,
        })
    }

    /// Test files whose name pairs with `target`'s.
    fn siblings(&self, target: u32) -> Vec<u32> {
        let file = &self.map.files[target as usize];
        if file.class == FileClass::Test || file.class == FileClass::Doc {
            return Vec::new();
        }
        let path = file.path.as_str();
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let Some((stem, ext)) = name.rsplit_once('.') else {
            return Vec::new();
        };
        let mut candidates: Vec<String> = Vec::new();
        let join = |directory: &str, file_name: String| {
            if directory.is_empty() {
                file_name
            } else {
                format!("{directory}/{file_name}")
            }
        };
        match ext {
            "py" => {
                for directory in [
                    dir.to_string(),
                    join(dir, "tests".into()),
                    join(dir, "test".into()),
                ] {
                    candidates.push(join(&directory, format!("test_{stem}.py")));
                    candidates.push(join(&directory, format!("{stem}_test.py")));
                }
            }
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => {
                for directory in [
                    dir.to_string(),
                    join(dir, "__tests__".into()),
                    join(dir, "tests".into()),
                ] {
                    for marker in ["test", "spec"] {
                        for test_ext in ["ts", "tsx", "js", "jsx", "mjs", "mts"] {
                            candidates
                                .push(join(&directory, format!("{stem}.{marker}.{test_ext}")));
                        }
                    }
                }
            }
            _ => {}
        }
        candidates
            .iter()
            .filter_map(|candidate| self.map.file_index(candidate))
            .map(|index| index as u32)
            .filter(|index| self.class(*index) == FileClass::Test)
            .collect()
    }
}

/// Facts recorded beside the map; `meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MainGraphMeta {
    pub schema: u32,
    pub commit: String,
    pub tracking_ref: String,
    pub built_at_ms: i64,
    pub engine_version: String,
    pub files: usize,
    pub parsed_files: usize,
    pub edges: usize,
    pub unresolved_local: usize,
    /// True when the build re-read only the files changed since `base_commit`.
    pub incremental: bool,
    pub base_commit: Option<String>,
    pub files_reparsed: usize,
    /// Consecutive incremental builds since the last full one.
    pub incremental_chain: u32,
    /// When the last full (non-incremental) build in this chain finished.
    pub last_full_build_ms: i64,
    pub phases_ms: BTreeMap<String, u64>,
    /// Parsed files, resolved references and unresolved local references by language.
    pub coverage: BTreeMap<String, LanguageCoverage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageCoverage {
    pub files: usize,
    pub resolved_refs: usize,
    pub unresolved_local_refs: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum MainGraphError {
    #[error("main graph I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("main graph format: {0}")]
    Format(String),
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> MainGraphError + '_ {
    move |source| MainGraphError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// A resolved generation: where it lives and what it says about itself.
#[derive(Debug, Clone)]
pub struct MainGraph {
    pub dir: PathBuf,
    pub meta: MainGraphMeta,
}

/// The host cache base, as `GraphStoreArtifactCache::for_environment` finds it.
pub fn host_cache_base() -> Option<PathBuf> {
    std::env::var_os("AETHYME_HOST_CACHE_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CACHE_HOME")
                .filter(|path| !path.is_empty())
                .map(|path| PathBuf::from(path).join("aethyme"))
        })
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            Some(if cfg!(target_os = "macos") {
                home.join("Library/Caches/Aethyme")
            } else {
                home.join(".cache/aethyme")
            })
        })
}

/// `<host cache>/main-graphs/<uuid>/`, or `<AETHYME_MAIN_GRAPH_DIR>/<uuid>/`
/// when the override is set. Either way the directory belongs to one
/// repository alone, so cleanup inside it never reaches another repository's.
pub fn main_graph_root(repository_uuid: &str) -> Option<PathBuf> {
    if repository_uuid.is_empty()
        || !repository_uuid
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return None;
    }
    if let Some(explicit) = std::env::var_os(MAIN_GRAPH_DIR_ENV).filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(explicit).join(repository_uuid));
    }
    Some(
        host_cache_base()?
            .join(MAIN_GRAPHS_DIR)
            .join(repository_uuid),
    )
}

fn generation_name(commit: &str) -> String {
    format!("gen-{commit}-s{MAIN_GRAPH_SCHEMA_VERSION}")
}

/// The schema a generation directory name carries, when the name is well
/// formed: `gen-<40 hex>-s<digits>` with an optional `-r<digits>` revision
/// suffix, which a rebuild of the same commit uses to get a fresh directory.
fn generation_schema(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("gen-")?;
    let (commit, tail) = rest.split_once("-s")?;
    let (schema, revision) = match tail.split_once("-r") {
        Some((schema, revision)) => (schema, Some(revision)),
        None => (tail, None),
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (commit.len() == 40
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        && digits(schema)
        && revision.is_none_or(digits))
    .then_some(schema)
}

fn valid_generation_name(name: &str) -> bool {
    generation_schema(name).is_some()
}

impl MainGraph {
    /// The generation `CURRENT` names, or `None` when there is none, `CURRENT`
    /// is malformed, or the generation was written under another schema. A
    /// reader that loses the race with a swap retries `CURRENT` once.
    pub fn resolve_root(root: &Path) -> Result<Option<MainGraph>, MainGraphError> {
        for attempt in 0..2 {
            let current = match fs::read_to_string(root.join(CURRENT_FILE)) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(io_error(&root.join(CURRENT_FILE))(source)),
            };
            let name = current.trim();
            if generation_schema(name) != Some(MAIN_GRAPH_SCHEMA_VERSION.to_string().as_str()) {
                return Ok(None);
            }
            let dir = root.join(name);
            match fs::read(dir.join(META_FILE)) {
                Ok(bytes) => {
                    let meta: MainGraphMeta = match serde_json::from_slice(&bytes) {
                        Ok(meta) => meta,
                        Err(_) => return Ok(None),
                    };
                    if meta.schema != MAIN_GRAPH_SCHEMA_VERSION {
                        return Ok(None);
                    }
                    return Ok(Some(MainGraph { dir, meta }));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && attempt == 0 => {
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(io_error(&dir.join(META_FILE))(source)),
            }
        }
        Ok(None)
    }

    /// Read and decode this generation's map.
    pub fn import_map(&self) -> Result<ImportMap, MainGraphError> {
        let path = self.dir.join(MAP_FILE);
        let length = fs::metadata(&path).map_err(io_error(&path))?.len();
        if length > MAX_MAP_BYTES {
            return Err(MainGraphError::Format(format!(
                "import map is {length} bytes, above the {MAX_MAP_BYTES} limit"
            )));
        }
        ImportMap::decode(&fs::read(&path).map_err(io_error(&path))?)
    }

    /// Resolve `root` and read its map, retrying when a swap removed the
    /// generation between the two steps (a reader that lost that race sees the
    /// new `CURRENT` on the next attempt).
    pub fn load_current(root: &Path) -> Result<Option<(MainGraph, ImportMap)>, MainGraphError> {
        let mut last = None;
        for _ in 0..3 {
            let Some(graph) = MainGraph::resolve_root(root)? else {
                return Ok(None);
            };
            match graph.import_map() {
                Ok(map) => return Ok(Some((graph, map))),
                Err(MainGraphError::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    last = Some(MainGraphError::Io {
                        path: graph.dir.clone(),
                        source,
                    });
                }
                Err(other) => return Err(other),
            }
        }
        match last {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// Record that a reader used `root`, at most once a minute.
    pub fn touch_last_used(root: &Path) {
        let path = root.join(LAST_USED_FILE);
        let fresh = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < LAST_USED_REFRESH);
        if fresh {
            return;
        }
        // A reader on a read-only cache has nothing to record; the expiry
        // then falls back to CURRENT's mtime.
        if let Ok(file) = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
        {
            file.set_modified(SystemTime::now()).ok();
        }
    }
}

/// Generation directories under `root`, newest first by modification time.
fn generations(root: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(valid_generation_name)
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        })
        .collect();
    found.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    found
}

fn sync_directory(path: &Path) -> Result<(), MainGraphError> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(io_error(path))
}

/// What [`publish_generation`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub generation: String,
    /// Older generations removed by this swap.
    pub pruned: usize,
    /// Size of the encoded map written.
    pub map_bytes: u64,
}

/// Write `map` and `meta` as a new generation and make it current.
///
/// The generation is written to `tmp-<pid>-<nanos>/`, fsynced, renamed to
/// `gen-<commit>-s<schema>`, and only then does `CURRENT` move, by renaming a
/// fully written `CURRENT.tmp-<pid>` over it. Then every generation except the
/// new one and the one it replaced is removed. A crash at any step leaves the
/// previous `CURRENT` serving.
pub fn publish_generation(
    root: &Path,
    meta: &MainGraphMeta,
    map: &ImportMap,
) -> Result<Published, MainGraphError> {
    fs::create_dir_all(root).map_err(io_error(root))?;
    let name = generation_name(&meta.commit);
    if !valid_generation_name(&name) {
        return Err(MainGraphError::Format(format!(
            "commit {:?} is not a 40-hex object id",
            meta.commit
        )));
    }
    let previous = fs::read_to_string(root.join(CURRENT_FILE))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| valid_generation_name(text));

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let staging = root.join(format!("tmp-{}-{nanos}", std::process::id()));
    fs::create_dir(&staging).map_err(io_error(&staging))?;
    let mut map_bytes = 0_u64;
    let write = (|| -> Result<(), MainGraphError> {
        let encoded = map.encode()?;
        map_bytes = encoded.len() as u64;
        let meta_bytes = serde_json::to_vec_pretty(meta)
            .map_err(|error| MainGraphError::Format(error.to_string()))?;
        for (file_name, bytes) in [(MAP_FILE, &encoded), (META_FILE, &meta_bytes)] {
            let path = staging.join(file_name);
            let mut file = fs::File::create(&path).map_err(io_error(&path))?;
            file.write_all(bytes).map_err(io_error(&path))?;
            file.sync_all().map_err(io_error(&path))?;
        }
        sync_directory(&staging)
    })();
    if let Err(error) = write {
        fs::remove_dir_all(&staging).ok();
        return Err(error);
    }

    // A rebuild of a commit that already has a generation gets a fresh
    // directory (a revision suffix) instead of replacing the old one, so a
    // reader holding the old directory is undisturbed and `CURRENT` below
    // always ends up naming the bytes just written.
    let mut name = name;
    let mut destination = root.join(&name);
    if destination.exists() {
        name = format!("{name}-r{nanos}");
        destination = root.join(&name);
    }
    fs::rename(&staging, &destination).map_err(io_error(&destination))?;
    sync_directory(root)?;

    let pointer = root.join(format!("{CURRENT_FILE}.tmp-{}", std::process::id()));
    {
        let mut file = fs::File::create(&pointer).map_err(io_error(&pointer))?;
        file.write_all(format!("{name}\n").as_bytes())
            .map_err(io_error(&pointer))?;
        file.sync_all().map_err(io_error(&pointer))?;
    }
    fs::rename(&pointer, root.join(CURRENT_FILE)).map_err(io_error(&pointer))?;
    sync_directory(root)?;

    let keep: HashSet<&str> = [Some(name.as_str()), previous.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let mut pruned = 0;
    for (path, _) in generations(root) {
        let is_kept = path
            .file_name()
            .and_then(|file_name| file_name.to_str())
            .is_some_and(|file_name| keep.contains(file_name));
        if !is_kept && fs::remove_dir_all(&path).is_ok() {
            pruned += 1;
        }
    }
    remove_stale_staging(root);
    Ok(Published {
        generation: name,
        pruned,
        map_bytes,
    })
}

/// Remove staging directories of dead builders.
fn remove_stale_staging(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let stale = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > STALE_TMP);
        if stale && (name.starts_with("tmp-") || name.starts_with("CURRENT.tmp-")) {
            let path = entry.path();
            if path.is_dir() {
                fs::remove_dir_all(path).ok();
            } else {
                fs::remove_file(path).ok();
            }
        }
    }
}

/// Number of `gen-*` directories under `root`.
pub fn generation_count(root: &Path) -> usize {
    generations(root).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_map() -> ImportMap {
        let file = |path: &str, class, refs| MapFile {
            path: path.to_string(),
            class,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs,
        };
        let reference = |kind, spec: &str, target: u32| RawRef {
            kind,
            spec: spec.to_string(),
            names: Vec::new(),
            targets: vec![target],
        };
        // 0 a.ts, 1 a.test.ts, 2 index.ts (barrel of a), 3 page.tsx (imports barrel),
        // 4 page.test.tsx (imports page), 5 notes.md (links a)
        ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            config_blobs: Vec::new(),
            files: vec![
                file("src/a.ts", FileClass::Source, vec![]),
                file(
                    "src/a.test.ts",
                    FileClass::Test,
                    vec![reference(EdgeKind::Import, "./a", 0)],
                ),
                file(
                    "src/index.ts",
                    FileClass::Source,
                    vec![reference(EdgeKind::Reexport, "./a", 0)],
                ),
                file(
                    "src/page.tsx",
                    FileClass::Source,
                    vec![reference(EdgeKind::Import, "./index", 2)],
                ),
                file(
                    "src/page.test.tsx",
                    FileClass::Test,
                    vec![reference(EdgeKind::Import, "./page", 3)],
                ),
                file(
                    "src/notes.md",
                    FileClass::Doc,
                    vec![reference(EdgeKind::DocLink, "a.ts", 0)],
                ),
            ],
        }
    }

    fn sorted(mut map: ImportMap) -> ImportMap {
        map.files.sort_by(|a, b| a.path.cmp(&b.path));
        map
    }

    #[test]
    fn related_follows_barrels_and_finds_tests_and_docs() {
        // Re-index so targets match the sorted order.
        let raw = sample_map();
        let order: Vec<String> = {
            let mut paths: Vec<String> = raw.files.iter().map(|file| file.path.clone()).collect();
            paths.sort();
            paths
        };
        let remap: Vec<u32> = raw
            .files
            .iter()
            .map(|file| order.iter().position(|path| *path == file.path).unwrap() as u32)
            .collect();
        let mut map = raw;
        for file in &mut map.files {
            for reference in &mut file.refs {
                for target in &mut reference.targets {
                    *target = remap[*target as usize];
                }
            }
        }
        let map = sorted(map);
        let query = map.query();
        let related = query.related("src/a.ts");
        assert!(related.known);
        let importers: Vec<&str> = related.importers.iter().map(|h| h.path.as_str()).collect();
        assert!(importers.contains(&"src/index.ts"), "{importers:?}");
        assert!(
            importers.contains(&"src/page.tsx"),
            "page must be found through the barrel: {importers:?}"
        );
        let tests: Vec<&str> = related.tests.iter().map(|h| h.path.as_str()).collect();
        assert!(tests.contains(&"src/a.test.ts"));
        assert!(tests.contains(&"src/page.test.tsx"), "{tests:?}");
        assert_eq!(related.docs.len(), 1);
        assert_eq!(related.docs[0].path, "src/notes.md");
        assert!(!query.related("src/missing.ts").known);
    }

    #[test]
    fn decode_rejects_out_of_range_targets_and_other_schemas() {
        let mut map = ImportMap::empty();
        map.files.push(MapFile {
            path: "a.ts".into(),
            class: FileClass::Source,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs: vec![RawRef {
                kind: EdgeKind::Import,
                spec: "./b".into(),
                names: Vec::new(),
                targets: vec![7],
            }],
        });
        assert!(ImportMap::decode(&map.encode().unwrap()).is_err());
        let mut other = ImportMap::empty();
        other.schema = 99;
        assert!(ImportMap::decode(&other.encode().unwrap()).is_err());
    }

    fn meta(commit: &str) -> MainGraphMeta {
        MainGraphMeta {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            commit: commit.to_string(),
            tracking_ref: "refs/remotes/origin/main".into(),
            built_at_ms: 0,
            engine_version: "test".into(),
            files: 0,
            parsed_files: 0,
            edges: 0,
            unresolved_local: 0,
            incremental: false,
            base_commit: None,
            files_reparsed: 0,
            incremental_chain: 0,
            last_full_build_ms: 0,
            phases_ms: BTreeMap::new(),
            coverage: BTreeMap::new(),
        }
    }

    fn sha(n: u32) -> String {
        format!("{n:040x}")
    }

    #[test]
    fn publish_keeps_two_generations_and_swaps_current() {
        let root = tempfile::tempdir().unwrap();
        let map = ImportMap::empty();
        for n in 1..=4 {
            publish_generation(root.path(), &meta(&sha(n)), &map).unwrap();
            let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
            assert_eq!(current.meta.commit, sha(n));
            assert!(generation_count(root.path()) <= GENERATIONS_KEPT);
        }
        assert_eq!(generation_count(root.path()), 2);
        assert!(
            MainGraph::resolve_root(root.path())
                .unwrap()
                .unwrap()
                .import_map()
                .is_ok()
        );
    }

    fn marked_map(path: &str) -> ImportMap {
        let mut map = ImportMap::empty();
        map.files.push(MapFile {
            path: path.into(),
            class: FileClass::Source,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs: Vec::new(),
        });
        map
    }

    #[test]
    fn republishing_a_commit_serves_the_new_bytes_and_leaves_the_old_directory() {
        let root = tempfile::tempdir().unwrap();
        let first = publish_generation(root.path(), &meta(&sha(1)), &marked_map("old.ts")).unwrap();
        let second =
            publish_generation(root.path(), &meta(&sha(1)), &marked_map("new.ts")).unwrap();
        assert_ne!(first.generation, second.generation);
        assert!(root.path().join(&first.generation).is_dir());
        let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
        assert_eq!(
            current.import_map().unwrap().files[0].path,
            "new.ts",
            "CURRENT names the bytes just written"
        );
        publish_generation(root.path(), &meta(&sha(1)), &marked_map("newer.ts")).unwrap();
        assert_eq!(generation_count(root.path()), 2);
    }

    #[test]
    fn publish_recovers_a_missing_current_for_an_existing_generation() {
        let root = tempfile::tempdir().unwrap();
        publish_generation(root.path(), &meta(&sha(2)), &marked_map("a.ts")).unwrap();
        // A crash between the generation rename and the CURRENT rename.
        fs::remove_file(root.path().join(CURRENT_FILE)).unwrap();
        assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
        publish_generation(root.path(), &meta(&sha(2)), &marked_map("b.ts")).unwrap();
        let current = MainGraph::resolve_root(root.path()).unwrap().unwrap();
        assert_eq!(current.meta.commit, sha(2));
        assert_eq!(current.import_map().unwrap().files[0].path, "b.ts");
    }

    #[test]
    fn revision_suffixed_generation_names_are_valid_and_junk_is_not() {
        let good = format!("gen-{}-s1", sha(3));
        assert!(valid_generation_name(&good));
        assert!(valid_generation_name(&format!("{good}-r123")));
        assert!(!valid_generation_name(&format!("{good}-r")));
        assert!(!valid_generation_name(&format!("{good}-rx")));
        assert!(!valid_generation_name(&format!("{good}-x1")));
    }

    #[test]
    fn the_override_directory_is_scoped_to_one_repository() {
        // Process-wide env: this is the only test that sets it.
        let shared = tempfile::tempdir().unwrap();
        // SAFETY: the only test in this binary that touches this variable, and
        // no other test reads it concurrently.
        unsafe { std::env::set_var(MAIN_GRAPH_DIR_ENV, shared.path()) };
        let root = main_graph_root("abc-123");
        let empty = main_graph_root("");
        // SAFETY: as above.
        unsafe { std::env::remove_var(MAIN_GRAPH_DIR_ENV) };
        assert_eq!(root, Some(shared.path().join("abc-123")));
        assert!(empty.is_none());
    }

    #[test]
    fn malformed_or_missing_current_resolves_to_none() {
        let root = tempfile::tempdir().unwrap();
        assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
        fs::write(root.path().join(CURRENT_FILE), "not-a-generation\n").unwrap();
        assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
        fs::write(
            root.path().join(CURRENT_FILE),
            format!("gen-{}-s1\n", sha(9)),
        )
        .unwrap();
        assert!(MainGraph::resolve_root(root.path()).unwrap().is_none());
    }

    #[test]
    fn a_reader_never_sees_a_partial_generation_across_many_swaps() {
        let root = tempfile::tempdir().unwrap();
        let map = ImportMap::empty();
        publish_generation(root.path(), &meta(&sha(1)), &map).unwrap();
        let path = root.path().to_path_buf();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_stop = stop.clone();
        let reader = std::thread::spawn(move || {
            let mut reads = 0_u64;
            while !reader_stop.load(std::sync::atomic::Ordering::Relaxed) {
                if MainGraph::load_current(&path)
                    .expect("a resolved generation is complete")
                    .is_some()
                {
                    reads += 1;
                }
            }
            reads
        });
        for n in 2..400 {
            publish_generation(root.path(), &meta(&sha(n)), &map).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(reader.join().unwrap() > 0);
        assert_eq!(generation_count(root.path()), 2);
    }

    #[test]
    fn root_requires_a_well_formed_uuid() {
        assert!(main_graph_root("").is_none());
        assert!(main_graph_root("../escape").is_none());
    }

    fn hub_map(tests: usize) -> ImportMap {
        let file = |path: String, class, refs| MapFile {
            path,
            class,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs,
        };
        let mut files = vec![file("pkg/a/hub.ts".into(), FileClass::Source, vec![])];
        for number in 0..tests {
            // Half sit beside the hub, half far away.
            let path = if number % 2 == 0 {
                format!("pkg/a/t{number:04}.test.ts")
            } else {
                format!("zzz/far/t{number:04}.test.ts")
            };
            files.push(file(
                path,
                FileClass::Test,
                vec![RawRef {
                    kind: EdgeKind::Import,
                    spec: "hub".into(),
                    names: Vec::new(),
                    targets: vec![0],
                }],
            ));
        }
        ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            config_blobs: Vec::new(),
            files,
        }
    }

    #[test]
    fn a_hub_lists_at_most_the_cap_nearest_first_and_reports_the_total() {
        let mut map = hub_map(1_500);
        map.files.sort_by(|a, b| a.path.cmp(&b.path));
        let related = map.query().related("pkg/a/hub.ts");
        assert_eq!(related.tests_total, 1_500);
        assert_eq!(related.tests.len(), MAX_RELATED_PER_LIST);
        assert!(related.truncated);
        // The 750 files beside the hub come before any distant one.
        assert!(
            related.tests[..750]
                .iter()
                .all(|hit| hit.path.starts_with("pkg/a/")),
            "{:?}",
            &related.tests[..3]
        );
        let under = hub_map(10);
        let small = under.query().related("pkg/a/hub.ts");
        assert!(!small.truncated);
        assert_eq!((small.tests_total, small.tests.len()), (10, 10));
    }

    #[test]
    fn configuration_files_that_govern_a_directory_are_scope_wide() {
        for (path, kind, ecosystem) in [
            ("package.json", "package_manifest", "javascript"),
            ("apps/web/package.json", "package_manifest", "javascript"),
            ("pnpm-lock.yaml", "lockfile", "javascript"),
            ("tsconfig.base.json", "ts_config", "javascript"),
            ("vite.config.ts", "build_or_test_config", "javascript"),
            ("vitest.config.ts", "build_or_test_config", "javascript"),
            (
                "vitest.admin-testing.config.ts",
                "build_or_test_config",
                "javascript",
            ),
            ("jest.config.js", "build_or_test_config", "javascript"),
            ("backend/conftest.py", "python_test_config", "python"),
            ("pytest.ini", "python_test_config", "python"),
            ("pyproject.toml", "python_test_config", "python"),
            ("uv.lock", "lockfile", "python"),
        ] {
            assert_eq!(scope_wide_kind(path), Some((kind, ecosystem)), "{path}");
        }
        for path in [
            "src/vite.ts",
            "config/budgets.json",
            "src/vitest.setup.ts",
            "src/config.ts",
            "docs/package.md",
            "src/viteish.config.ts",
        ] {
            assert_eq!(scope_wide_kind(path), None, "{path}");
        }
    }

    #[test]
    fn a_string_literal_naming_a_manifest_does_not_relate_its_readers() {
        let file = |path: &str, class, refs| MapFile {
            path: path.to_string(),
            class,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs,
        };
        let read = |target: u32| RawRef {
            kind: EdgeKind::DataRef,
            spec: "x".into(),
            names: Vec::new(),
            targets: vec![target],
        };
        let import = |target: u32| RawRef {
            kind: EdgeKind::Import,
            spec: "./reader".into(),
            names: Vec::new(),
            targets: vec![target],
        };
        // Sorted by path: 0 budgets.test.ts (reads the budgets), 1
        // config/budgets.json, 2 manifest.test.ts (reads the manifest), 3
        // package.json, 4 reader.test.ts (imports the reader), 5 reader.ts
        // (reads both).
        let map = ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            config_blobs: Vec::new(),
            files: vec![
                file("budgets.test.ts", FileClass::Test, vec![read(1)]),
                file("config/budgets.json", FileClass::Config, vec![]),
                file("manifest.test.ts", FileClass::Test, vec![read(3)]),
                file("package.json", FileClass::Config, vec![]),
                file("reader.test.ts", FileClass::Test, vec![import(5)]),
                file("reader.ts", FileClass::Source, vec![read(1), read(3)]),
            ],
        };
        let query = map.query();
        let budgets = query.related("config/budgets.json");
        let tests: Vec<(&str, &str)> = budgets
            .tests
            .iter()
            .map(|hit| (hit.path.as_str(), hit.reached.as_str()))
            .collect();
        assert_eq!(
            tests,
            [("budgets.test.ts", "data"), ("reader.test.ts", "data_2hop")]
        );
        let manifest = query.related("package.json");
        assert!(manifest.tests.is_empty(), "{:?}", manifest.tests);
        assert!(manifest.importers.is_empty(), "{:?}", manifest.importers);
        assert!(manifest.scope_wide.is_some());
    }

    #[test]
    fn a_wide_reader_ranks_its_two_hop_tests_after_a_narrow_one() {
        let file = |path: &str, class, refs| MapFile {
            path: path.to_string(),
            class,
            lang: Lang::TypeScript,
            oid: [0; 20],
            refs,
        };
        let edge = |kind, target: u32| RawRef {
            kind,
            spec: "x".into(),
            names: Vec::new(),
            targets: vec![target],
        };
        // Sorted by path: 0 a.json .. 3 d.json, 4 narrow.ts (reads a.json),
        // 5 wide.test.ts (imports wide.ts), 6 wide.ts (reads all four), 7
        // zz.test.ts (imports narrow.ts). By path alone wide.test.ts is first.
        let map = ImportMap {
            schema: MAIN_GRAPH_SCHEMA_VERSION,
            config_fingerprint: String::new(),
            config_blobs: Vec::new(),
            files: vec![
                file("a.json", FileClass::Config, vec![]),
                file("b.json", FileClass::Config, vec![]),
                file("c.json", FileClass::Config, vec![]),
                file("d.json", FileClass::Config, vec![]),
                file(
                    "narrow.ts",
                    FileClass::Source,
                    vec![edge(EdgeKind::DataRef, 0)],
                ),
                file(
                    "wide.test.ts",
                    FileClass::Test,
                    vec![edge(EdgeKind::Import, 6)],
                ),
                file(
                    "wide.ts",
                    FileClass::Source,
                    (0..4)
                        .map(|target| edge(EdgeKind::DataRef, target))
                        .collect(),
                ),
                file(
                    "zz.test.ts",
                    FileClass::Test,
                    vec![edge(EdgeKind::Import, 4)],
                ),
            ],
        };
        let related = map.query().related("a.json");
        let tests: Vec<&str> = related.tests.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(tests, ["zz.test.ts", "wide.test.ts"]);
    }

    #[test]
    fn a_scope_wide_file_reports_its_directory_and_how_many_tests_it_governs() {
        let mut map = hub_map(6);
        map.files.push(MapFile {
            path: "pkg/a/package.json".into(),
            class: FileClass::Config,
            lang: Lang::Unparsed,
            oid: [0; 20],
            refs: Vec::new(),
        });
        map.files.sort_by(|a, b| a.path.cmp(&b.path));
        let related = map.query().related("pkg/a/package.json");
        let scope = related.scope_wide.expect("package.json is scope-wide");
        assert_eq!(scope.scope, "pkg/a");
        assert_eq!(scope.kind, "package_manifest");
        assert_eq!(scope.tests_in_scope, 3);
        assert!(
            related.tests.is_empty(),
            "the governed tests are not listed"
        );
        assert!(map.query().related("pkg/a/hub.ts").scope_wide.is_none());
    }
}
