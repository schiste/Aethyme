//! Moving around the module tree and the crate graph.

use super::join;
use super::rust_cargo::CrateInfo;
use super::rust_model::{Node, RustModel};

/// Where a path's first segment points.
pub(super) enum Root {
    /// A workspace crate, by index.
    Workspace(usize),
    /// A declared dependency, or the standard library: not in this repository.
    External,
    /// Nothing declares it.
    Unknown,
}

impl RustModel {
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

    /// The package whose directory contains `path`, the deepest one.
    pub(super) fn crate_of(&self, path: &str) -> Option<&CrateInfo> {
        self.crates
            .iter()
            .filter(|krate| krate.dir.is_empty() || path.starts_with(&format!("{}/", krate.dir)))
            .max_by_key(|krate| krate.dir.len())
    }

    /// What `name` means as the first segment of a path in a file of `from`:
    /// a dependency of its package (through a rename, a `path` or the
    /// workspace's entry), the package itself, a standard crate, or any
    /// workspace crate of that name.
    pub(super) fn dependency(&self, from: Option<&CrateInfo>, name: &str) -> Root {
        if matches!(name, "std" | "core" | "alloc" | "proc_macro" | "test") {
            return Root::External;
        }
        if let Some(krate) = from {
            if let Some(declared) = krate.deps.get(name) {
                let mut dep = declared.clone();
                if let Some(shared) = dep
                    .workspace
                    .then(|| self.workspace_deps.get(name))
                    .flatten()
                {
                    dep.package.clone_from(&shared.package);
                    dep.path.clone_from(&shared.path);
                }
                let found = dep
                    .path
                    .as_ref()
                    .and_then(|path| self.by_dir.get(path))
                    .or_else(|| self.by_name.get(dep.package.as_deref().unwrap_or(name)));
                return found.map_or(Root::External, |index| Root::Workspace(*index));
            }
            if krate.name == name
                && let Some(index) = self.by_name.get(name)
            {
                return Root::Workspace(*index);
            }
        }
        self.by_name
            .get(name)
            .map_or(Root::Unknown, |index| Root::Workspace(*index))
    }
}
