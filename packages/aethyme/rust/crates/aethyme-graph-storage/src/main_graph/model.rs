//! What the map records about each tracked file.

use serde::{Deserialize, Serialize};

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
