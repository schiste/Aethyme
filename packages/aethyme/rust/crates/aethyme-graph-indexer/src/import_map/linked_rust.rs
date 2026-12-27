//! The Rust module tree of a checkout, for the fragment linker.

use std::path::Path;

use ra_ap_syntax::ast;
use ra_ap_syntax::{AstNode, Edition, SourceFile};

use super::rust_extract::visit;
use super::*;

pub(crate) struct RustPaths {
    model: RustModel,
    positions: HashMap<String, u32>,
    paths: Vec<String>,
}

impl std::fmt::Debug for RustPaths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RustPaths({} files)", self.paths.len())
    }
}

impl RustPaths {
    /// Read the manifests and Rust sources among `source_paths`. A file that
    /// cannot be read declares nothing, so paths through it stay unresolved.
    pub(crate) fn build(root: &Path, source_paths: &[String]) -> Self {
        let paths: Vec<String> = source_paths
            .iter()
            .filter(|path| lang_of(path) == Lang::Rust)
            .cloned()
            .collect();
        let read = |path: &str| std::fs::read(root.join(path)).unwrap_or_default();
        let configs: HashMap<String, Vec<u8>> = source_paths
            .iter()
            .filter(|path| file_name(path) == "Cargo.toml")
            .map(|path| (path.clone(), read(path)))
            .collect();
        let parse = |path: &String| MapFile {
            path: path.clone(),
            class: classify(path, Lang::Rust),
            lang: Lang::Rust,
            oid: [0; 20],
            refs: declaration_refs(&read(path)),
        };
        // The parser recurses per nesting level, so it gets a deep stack.
        let files: Vec<MapFile> = rayon::ThreadPoolBuilder::new()
            .stack_size(EXTRACT_STACK_BYTES)
            .build()
            .map_or_else(
                |_| paths.iter().map(parse).collect(),
                |pool| pool.install(|| paths.par_iter().map(parse).collect()),
            );
        let positions: HashMap<String, u32> = paths.iter().cloned().zip(0..).collect();
        let lookup = |path: &str| positions.get(path).copied();
        let model = RustModel::build(&configs, &lookup, &files);
        RustPaths {
            model,
            positions,
            paths,
        }
    }

    /// The file a `use` path of `from` leads to: the last module it walks to.
    pub(crate) fn file_of(&self, from: &str, spec: &str) -> Option<&str> {
        if spec.is_empty() {
            return None;
        }
        let reference = RawRef {
            kind: aethyme_graph_storage::main_graph::EdgeKind::Import,
            spec: spec.to_string(),
            names: Vec::new(),
            targets: Vec::new(),
        };
        let lookup = |path: &str| self.positions.get(path).copied();
        let (found, _) = self.model.resolve(&lookup, from, &reference);
        self.paths.get(*found.first()? as usize).map(String::as_str)
    }
}

/// The `mod`, `use` and `extern crate` items of a file, inline modules
/// included. Function bodies are not walked: the linker never asks about the
/// paths written in code, which are most of what a full extraction reads.
fn declaration_refs(bytes: &[u8]) -> Vec<RawRef> {
    if !nesting_within_limit(bytes) {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(bytes);
    let tree = SourceFile::parse(&text, Edition::CURRENT).tree();
    let mut refs = Vec::new();
    let mut contexts: Vec<Vec<String>> = vec![Vec::new()];
    let mut stack = vec![(tree.syntax().clone(), 0)];
    while let Some((node, context)) = stack.pop() {
        for child in node.children() {
            if ast::ItemList::can_cast(child.kind()) {
                stack.push((child, context));
            } else if (ast::Module::can_cast(child.kind())
                || ast::Use::can_cast(child.kind())
                || ast::ExternCrate::can_cast(child.kind()))
                && let Some(next) = visit(&child, &mut contexts, context, &mut refs)
            {
                stack.push((child, next));
            }
        }
    }
    refs
}
