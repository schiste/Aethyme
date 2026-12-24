//! Rust `use` imports.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn resolve_rust_import(
        &self,
        source_path: &str,
        import: &FileImport,
        seen: &mut Seen,
    ) -> Option<ResolvedRecord> {
        if !import.is_named {
            return None;
        }
        let path = import.path.trim_end_matches("::self");
        let (holder_path, name) = path.rsplit_once("::").unwrap_or(("", path));
        let rust = self.rust.as_ref()?;
        let target = rust.file_of(source_path, path);
        let holder = rust.file_of(source_path, holder_path);
        // The last segment moved to another file: it names a module.
        if let Some(target) = target
            && (holder_path.is_empty() || Some(target) != holder)
        {
            // A function may share the module's name; calls need it.
            let mut functions =
                holder.map_or_else(Vec::new, |holder| self.symbol_in(holder, name, seen));
            functions.retain(|record| record.kind == NodeKind::Function);
            return unique(functions).or_else(|| self.files.get(target).cloned());
        }
        if let Some(holder) = holder {
            // `a::Kind::Item`, with `Kind` an item of `a`, names no symbol.
            if let Some((above, owner)) = holder_path.rsplit_once("::")
                && rust.file_of(source_path, above) == Some(holder)
                && !self.own_symbols(holder, owner).is_empty()
            {
                return None;
            }
            let hits = self.symbol_in(holder, name, seen);
            if !hits.is_empty() {
                return unique(hits);
            }
        }
        self.rust_default_layout(source_path, path, seen)
    }

    /// A `crate::` path by Cargo's default file layout, for a tree whose
    /// `mod` declarations do not name the module.
    fn rust_default_layout(
        &self,
        source_path: &str,
        path: &str,
        seen: &mut Seen,
    ) -> Option<ResolvedRecord> {
        let modules = path.strip_prefix("crate::")?.replace("::", "/");
        let mut root = parent(source_path);
        while !root.is_empty() && root.rsplit('/').next() != Some("src") {
            root = parent(root);
        }
        let module = |stem: &str| {
            [format!("{stem}.rs"), format!("{stem}/mod.rs")]
                .into_iter()
                .find_map(|candidate| self.files.get(&candidate))
        };
        if let Some(file) = module(&join(root, &modules)) {
            return Some(file.clone());
        }
        let (holder, name) = modules.rsplit_once('/')?;
        let file = module(&join(root, holder))?;
        unique(self.symbol_in(&file.file, name, seen))
    }
}
