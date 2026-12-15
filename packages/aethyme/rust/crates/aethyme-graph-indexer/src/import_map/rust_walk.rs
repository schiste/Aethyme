//! Resolving a Rust reference to a file: `mod x;`, and `use` paths from
//! `crate`, `self`, `super`, a sibling module or a workspace crate.

use aethyme_graph_storage::main_graph::RawRef;

use super::rust_dirs::inline_of;
use super::rust_model::{Node, RustModel};

impl RustModel {
    pub(super) fn resolve(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        from: &str,
        reference: &RawRef,
    ) -> Vec<u32> {
        let Some(index) = lookup(from) else {
            return Vec::new();
        };
        let here: Node = (index, inline_of(&reference.names));
        if let Some(name) = reference.spec.strip_prefix("mod ") {
            let found = self
                .children
                .get(&here)
                .and_then(|children| children.get(name));
            return found.copied().into_iter().collect();
        }
        self.walk_use(lookup, &here, &reference.spec)
            .map(|(file, _)| file)
            .into_iter()
            .collect()
    }

    /// The deepest module the path names; the rest names items inside it.
    fn walk_use(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        here: &Node,
        spec: &str,
    ) -> Option<Node> {
        let mut segments = spec.trim_start_matches("::").split("::").peekable();
        let first = segments.next()?;
        let mut node: Node = match first {
            "crate" => (self.root_of(lookup, here.0), String::new()),
            "self" => here.clone(),
            "super" => self.parent_node(here)?,
            name => match self.child(here, name) {
                Some(child) => child,
                None => {
                    let krate = &self.crates[*self.by_name.get(name)?];
                    (lookup(&krate.roots[0])?, String::new())
                }
            },
        };
        while first == "super" && segments.peek() == Some(&"super") {
            segments.next();
            node = self.parent_node(&node)?;
        }
        for segment in segments {
            match self.child(&node, segment) {
                Some(child) => node = child,
                None => break,
            }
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
        let package = self
            .crates
            .iter()
            .filter(|krate| krate.dir.is_empty() || path.starts_with(&format!("{}/", krate.dir)))
            .max_by_key(|krate| krate.dir.len());
        package
            .and_then(|krate| krate.roots.iter().find_map(|root| lookup(root)))
            .unwrap_or(top)
    }
}
