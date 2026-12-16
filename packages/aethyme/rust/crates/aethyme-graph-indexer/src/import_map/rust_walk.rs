//! Resolving a Rust reference to a file: `mod x;`, `include!`, and paths from
//! `crate`, `self`, `super`, a sibling module, a glob import, a dependency
//! of the package or the standard library.
//!
//! Each answer is `(targets, unresolved-local)`. A reference is
//! unresolved-local when it should name something of this repository and
//! finds nothing: a missing module file, a `#[path]` or `include!` outside the
//! package, a path whose first segment is neither a local name, a dependency
//! nor the standard library. The check cannot call such a file clean.

use aethyme_graph_storage::main_graph::RawRef;

use super::rust_dirs::inline_of;
use super::rust_model::{Node, RustModel};
use super::rust_nodes::Root;

/// Where a walk starts.
enum Start {
    At(Node),
    /// No file to reach; the flag says whether that is a failure.
    Nowhere(bool),
}

impl RustModel {
    pub(super) fn resolve(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        from: &str,
        reference: &RawRef,
    ) -> (Vec<u32>, bool) {
        let Some(index) = lookup(from) else {
            return (Vec::new(), false);
        };
        let here: Node = (index, inline_of(&reference.names));
        let spec = reference.spec.as_str();
        if let Some(name) = spec.strip_prefix("mod ") {
            return self.resolve_mod(&here, name, reference);
        }
        if let Some(file) = spec.strip_prefix("include ") {
            return self.resolve_include(lookup, from, file);
        }
        // `::name` and `extern crate name` reach the extern prelude only: a
        // local module or an imported item of that name is not the target.
        let absolute = spec.starts_with("::") || spec.starts_with("extern crate ");
        let path = spec.strip_prefix("extern crate ").unwrap_or(spec);
        let mut segments = path.trim_start_matches("::").split("::").peekable();
        let Some(first) = segments.next() else {
            return (Vec::new(), false);
        };
        let mut node = match self.start(lookup, &here, first, absolute) {
            Start::At(node) => node,
            Start::Nowhere(flag) => return (Vec::new(), flag),
        };
        while first == "super" && segments.peek() == Some(&"super") {
            segments.next();
            let Some(parent) = self.parent_node(&node) else {
                return (Vec::new(), true);
            };
            node = parent;
        }
        for segment in segments {
            match self.child(&node, segment) {
                Some(child) => node = child,
                None => break,
            }
        }
        (vec![node.0], false)
    }

    fn start(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        here: &Node,
        first: &str,
        absolute: bool,
    ) -> Start {
        let own = self.paths.get(&here.0).map_or("", String::as_str);
        match first {
            "crate" => Start::At((self.root_of(lookup, here.0), String::new())),
            "self" => Start::At(here.clone()),
            "super" => self
                .parent_node(here)
                .map_or(Start::Nowhere(true), Start::At),
            name => {
                if !absolute && let Some(child) = self.child(here, name) {
                    return Start::At(child);
                }
                let scope = self.scopes.get(&here.0);
                if !absolute && scope.is_some_and(|scope| scope.names.contains(name)) {
                    return Start::Nowhere(false);
                }
                let crate_name = scope
                    .filter(|_| !absolute)
                    .and_then(|scope| scope.aliases.get(name))
                    .map_or(name, String::as_str);
                match self.dependency(self.crate_of(own), crate_name) {
                    Root::Workspace(index) => lookup(&self.crates[index].roots[0])
                        .map_or(Start::Nowhere(false), |root| {
                            Start::At((root, String::new()))
                        }),
                    Root::External => Start::Nowhere(false),
                    Root::Unknown => {
                        // A glob import may bring the module into scope.
                        let imported = scope
                            .filter(|_| !absolute)
                            .into_iter()
                            .flat_map(|scope| &scope.globs)
                            .find_map(|(_, spec)| {
                                self.resolve_glob(lookup, here, spec)
                                    .and_then(|node| self.child(&node, name))
                            });
                        match imported {
                            Some(node) => Start::At(node),
                            None => Start::Nowhere(
                                absolute || scope.is_none_or(|scope| scope.globs.is_empty()),
                            ),
                        }
                    }
                }
            }
        }
    }

    /// The module a glob import's path names, when it is in this repository.
    fn resolve_glob(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        here: &Node,
        spec: &str,
    ) -> Option<Node> {
        let mut segments = spec.trim_start_matches("::").split("::");
        let mut node = match segments.next()? {
            "crate" => (self.root_of(lookup, here.0), String::new()),
            "self" => here.clone(),
            "super" => self.parent_node(here)?,
            name => self.child(here, name)?,
        };
        for segment in segments {
            node = self.child(&node, segment)?;
        }
        Some(node)
    }

    /// The crate root `index` belongs to: the top of its chain of declaring
    /// modules, or its package's library when it is declared by nothing and
    /// is not a root itself.
    fn root_of(&self, lookup: &dyn Fn(&str) -> Option<u32>, index: u32) -> u32 {
        let mut top = index;
        for _ in 0..256 {
            match self.parent.get(&top) {
                Some((above, _)) if *above != top => top = *above,
                _ => break,
            }
        }
        let path = self.paths.get(&top).map_or("", String::as_str);
        if self.root_paths.contains(path) || self.is_root_like(path) {
            return top;
        }
        self.crate_of(path)
            .and_then(|krate| krate.roots.iter().find_map(|root| lookup(root)))
            .unwrap_or(top)
    }
}
