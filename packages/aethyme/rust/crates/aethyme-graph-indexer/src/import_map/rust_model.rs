//! The module tree of the Rust files of a map, read from their `mod x;`
//! declarations, and the workspace crates `use` can name.

use std::collections::{HashMap, HashSet};

use aethyme_graph_storage::main_graph::{Lang, MapFile};

use super::rust_cargo::{CrateInfo, parse_cargo};
use super::rust_dirs::inline_of;
use super::rust_extract::PATH_ATTR;
use super::{file_name, join};

/// A module: the file it lives in and the inline modules within it (`a/b`).
pub(super) type Node = (u32, String);

#[derive(Default)]
pub(super) struct RustModel {
    pub crates: Vec<CrateInfo>,
    pub by_name: HashMap<String, usize>,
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
            if let Some(krate) = parse_cargo(path, &configs[path]) {
                model
                    .by_name
                    .entry(krate.name.clone())
                    .or_insert(model.crates.len());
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
                let Some(name) = reference.spec.strip_prefix("mod ") else {
                    continue;
                };
                let attr = reference
                    .names
                    .iter()
                    .find_map(|entry| entry.strip_prefix(PATH_ATTR));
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

    /// The module `name` inside `node`, declared by `mod name;` or inline.
    pub(super) fn child(&self, node: &Node, name: &str) -> Option<Node> {
        if let Some(file) = self
            .children
            .get(node)
            .and_then(|children| children.get(name))
        {
            return Some((*file, String::new()));
        }
        let inline = (node.0, join(&node.1, name));
        self.inline_modules.contains(&inline).then_some(inline)
    }

    /// The module that contains `node`.
    pub(super) fn parent_node(&self, node: &Node) -> Option<Node> {
        if node.1.is_empty() {
            return self.parent.get(&node.0).cloned();
        }
        let up = node.1.rsplit_once('/').map_or("", |(head, _)| head);
        Some((node.0, up.to_string()))
    }
}
