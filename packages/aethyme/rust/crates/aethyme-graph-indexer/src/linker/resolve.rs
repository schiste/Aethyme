//! Resolving import edges against the index.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn resolve_edge(
        &self,
        source_path: &str,
        placeholder: &Node,
        attrs: &EdgeAttributes,
        local_import_bindings: &HashMap<String, Vec<ResolvedRecord>>,
    ) -> Option<ResolvedRecord> {
        match attrs {
            EdgeAttributes::Imports { .. } => {
                self.resolve_imports_edge(source_path, placeholder, attrs)
            }
            EdgeAttributes::Calls => {
                self.resolve_calls_edge(source_path, placeholder, local_import_bindings)
            }
            _ => None,
        }
    }

    /// Try to resolve a placeholder + the import edge that points
    /// at it. Returns the unique matched record on success, None
    /// if the placeholder cannot be resolved unambiguously.
    pub(in crate::linker) fn resolve_imports_edge(
        &self,
        source_path: &str,
        placeholder: &Node,
        attrs: &EdgeAttributes,
    ) -> Option<ResolvedRecord> {
        let Node::UnresolvedSymbol(p) = placeholder else {
            return None; // Caller error — fail closed.
        };
        let EdgeAttributes::Imports {
            import_path,
            is_namespace,
            is_named,
            ..
        } = attrs
        else {
            return None; // Same: Imports edge expected.
        };

        let import_path: &str = import_path;
        let binding = p.name();

        if *is_namespace {
            // Relative namespace imports need the importing path as their
            // resolution anchor; package names retain literal lookup.
            if is_relative_module_specifier(import_path) {
                return self.resolve_relative_import_file(source_path, import_path);
            }
            return self.module_to_file_node.get(import_path).cloned();
        }

        if *is_named {
            // Relative TypeScript imports carry their module specifier before
            // the final separator and must resolve within the same repository.
            let (module_part, symbol_part) = split_import_path(import_path);
            if is_relative_module_specifier(module_part) {
                let file = self.resolve_relative_import_file(source_path, module_part)?;
                let hits = self
                    .by_module_and_name
                    .get(&(file.module, symbol_part.to_string()))?;
                return (hits.len() == 1).then(|| hits[0].clone());
            }
            // Relative Python imports still need package context that its
            // indexer does not encode.
            if import_path.starts_with('.') {
                return None;
            }
            // A bare JS/TS specifier names a package or a path alias this
            // linker cannot resolve. The name-only fallbacks below would bind
            // `import { request } from 'http-lib'` to whichever repository
            // function happens to be called `request`, and every call through
            // that binding would become a false Calls edge.
            if is_script_source(source_path) {
                return None;
            }
            // Fast path: look up (module, symbol). One record only?
            // Resolve. Multiple? Ambiguous → skip.
            if !module_part.is_empty()
                && let Some(hits) = self
                    .by_module_and_name
                    .get(&(module_part.to_string(), symbol_part.to_string()))
                && hits.len() == 1
            {
                return Some(hits[0].clone());
            }
            // A `::`-separated path names a file module rather than a
            // dotted Python package, so retry the module lookup with the
            // separator normalized. `crate::store::helper` →
            // `crate.store.helper`, which is how `synthesize_module_name`
            // renders a module built from a source path.
            if import_path.contains("::") {
                let dotted = import_path.replace("::", ".");
                if let Some(file_rec) = self.module_to_file_node.get(&dotted) {
                    return Some(file_rec.clone());
                }
            }
            // Fallback: maybe the imported name is itself a
            // submodule (e.g. `from package import submodule`).
            // Look for a module file whose name matches the dotted
            // path.
            if let Some(file_rec) = self.module_to_file_node.get(import_path) {
                return Some(file_rec.clone());
            }
            // Last resort: name-only across all shards. Only resolve
            // if exactly one record exists with that name.
            if let Some(hits) = self.by_name.get(symbol_part)
                && hits.len() == 1
            {
                return Some(hits[0].clone());
            }
            // Even-laster resort: try by_name on the *binding* (in
            // case symbol_part computation was off — defensive).
            if symbol_part != binding
                && let Some(hits) = self.by_name.get(binding)
                && hits.len() == 1
            {
                return Some(hits[0].clone());
            }
        }

        None
    }

    fn resolve_relative_import_file(
        &self,
        source_path: &str,
        import_path: &str,
    ) -> Option<ResolvedRecord> {
        let normalized = normalize_relative_module_path(source_path, import_path)?;
        let module = synthesize_module_name(&normalized);
        if let Some(file) = self.module_to_file_node.get(&module) {
            return Some(file.clone());
        }

        let index_module = synthesize_module_name(&format!("{normalized}/index"));
        self.module_to_file_node.get(&index_module).cloned()
    }
}
