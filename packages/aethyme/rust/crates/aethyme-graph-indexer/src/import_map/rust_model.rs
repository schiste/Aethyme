//! The module tree of the Rust files of a map, read from their `mod x;`
//! declarations, the workspace crates `use` can name, and what each file
//! binds by name.

use std::collections::{BTreeMap, HashMap, HashSet};

use aethyme_graph_storage::main_graph::{Lang, MapFile};

use super::rust_cargo::{CrateInfo, Dep, parse_cargo};
use super::rust_dirs::inline_of;
use super::rust_extract::{ALIAS, EXPR, GLOB, PATH_ATTR};
use super::{file_name, join};

/// A module: the file it lives in and the inline modules within it (`a/b`).
pub(super) type Node = (u32, String);

/// Names a file binds: modules, `use` leaves and aliases, `extern crate`.
#[derive(Default)]
pub(super) struct FileScope {
    pub names: HashSet<String>,
    /// `extern crate x as y`: `y` to `x`.
    pub aliases: HashMap<String, String>,
    /// `use a::b::*`: the path, which may bring any child of `b` into scope.
    pub globs: Vec<(String, String)>,
}

#[derive(Default)]
pub(super) struct RustModel {
    pub crates: Vec<CrateInfo>,
    pub by_name: HashMap<String, usize>,
    pub by_dir: HashMap<String, usize>,
    /// `[workspace.dependencies]` of every manifest that has one.
    pub workspace_deps: BTreeMap<String, Dep>,
    pub root_paths: HashSet<String>,
    /// `mod x;` declarations: module to child name to the file it names.
    pub children: HashMap<Node, HashMap<String, u32>>,
    /// Inline modules that contain a declaration.
    pub inline_modules: HashSet<Node>,
    /// Declaring module of each file a `mod x;` resolved to.
    pub parent: HashMap<u32, Node>,
    /// Files loaded through `#[path]`, which own their directory.
    pub owners: HashSet<u32>,
    /// Path of each Rust file, by index.
    pub paths: HashMap<u32, String>,
    pub scopes: HashMap<u32, FileScope>,
}

impl RustModel {
    pub(super) fn build(
        configs: &HashMap<String, Vec<u8>>,
        lookup: &dyn Fn(&str) -> Option<u32>,
        files: &[MapFile],
    ) -> Self {
        let mut model = Self::default();
        let mut paths: Vec<&String> = configs
            .keys()
            .filter(|path| file_name(path) == "Cargo.toml")
            .collect();
        paths.sort();
        for path in paths {
            let Ok(manifest) = parse_cargo(path, &configs[path]) else {
                continue;
            };
            model.workspace_deps.extend(manifest.workspace_deps);
            if let Some(krate) = manifest.package {
                model
                    .by_name
                    .entry(krate.name.clone())
                    .or_insert(model.crates.len());
                model.by_dir.insert(krate.dir.clone(), model.crates.len());
                model.root_paths.extend(krate.roots.iter().cloned());
                model.crates.push(krate);
            }
        }
        // Files a `#[path]` loads first: they decide where their own
        // children live, which every other declaration may depend on.
        model.link(lookup, files, true);
        model.link(lookup, files, false);
        model
    }

    fn link(&mut self, lookup: &dyn Fn(&str) -> Option<u32>, files: &[MapFile], attrs_only: bool) {
        for (position, file) in files.iter().enumerate() {
            if file.lang != Lang::Rust {
                continue;
            }
            let index = position as u32;
            if !attrs_only {
                self.paths.insert(index, file.path.clone());
            }
            for reference in &file.refs {
                let attr = reference
                    .names
                    .iter()
                    .find_map(|entry| entry.strip_prefix(PATH_ATTR));
                if !attrs_only {
                    self.bind(index, reference);
                }
                let Some(name) = reference.spec.strip_prefix("mod ") else {
                    continue;
                };
                if attrs_only && attr.is_none() {
                    continue;
                }
                let inline = inline_of(&reference.names);
                let Some(child) = self.mod_file(lookup, (&file.path, index), &inline, name, attr)
                else {
                    continue;
                };
                if attr.is_some() {
                    self.owners.insert(child);
                }
                let mut prefix = String::new();
                for part in inline.split('/').filter(|part| !part.is_empty()) {
                    prefix = join(&prefix, part);
                    self.inline_modules.insert((index, prefix.clone()));
                }
                self.parent.entry(child).or_insert((index, inline.clone()));
                self.children
                    .entry((index, inline))
                    .or_default()
                    .insert(name.to_string(), child);
            }
        }
    }

    /// What `reference` binds in its file's scope.
    fn bind(&mut self, index: u32, reference: &aethyme_graph_storage::main_graph::RawRef) {
        let scope = self.scopes.entry(index).or_default();
        let spec = reference.spec.as_str();
        let alias = reference
            .names
            .iter()
            .find_map(|name| name.strip_prefix(ALIAS));
        if let Some(module) = spec.strip_prefix("mod ") {
            scope.names.insert(module.to_string());
        } else if let Some(krate) = spec.strip_prefix("extern crate ") {
            scope
                .aliases
                .insert(alias.unwrap_or(krate).to_string(), krate.to_string());
        } else if spec.starts_with("include ") || reference.names.iter().any(|n| n == EXPR) {
        } else if reference.names.iter().any(|name| name == GLOB) {
            scope
                .globs
                .push((inline_of(&reference.names), spec.to_string()));
        } else if let Some(last) = alias.or_else(|| spec.rsplit("::").next()) {
            scope.names.insert(last.to_string());
        }
    }
}
