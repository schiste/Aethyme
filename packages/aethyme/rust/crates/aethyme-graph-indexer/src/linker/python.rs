//! Python imports.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn resolve_python_import(
        &self,
        source_path: &str,
        import: &FileImport,
        seen: &mut Seen,
    ) -> Option<ResolvedRecord> {
        let path = import.path.as_str();
        // A file's own relative import stays unresolved; one that re-exports
        // a name for somebody else's import is followed.
        if path.starts_with('.') && seen.is_empty() {
            return None;
        }
        if import.is_namespace {
            return (!path.ends_with('*'))
                .then(|| self.python_module(source_path, path))
                .flatten()
                .cloned();
        }
        if !import.is_named {
            return None;
        }
        // `a.b.name` splits into module `a.b` and `name`; `..name` into the
        // package `..` and `name`.
        let dot = path.rfind('.').map_or(0, |dot| dot + 1);
        let (head, name) = path.split_at(dot);
        // An attribute of the module first, then a submodule of the package.
        if !head.is_empty()
            && let Some(file) = self.python_module(source_path, module_of(head))
        {
            let hits = self.symbol_in(&file.file, name, seen);
            if !hits.is_empty() {
                return unique(hits);
            }
        }
        self.python_module(source_path, path).cloned()
    }

    pub(in crate::linker) fn python_module(
        &self,
        source_path: &str,
        dotted: &str,
    ) -> Option<&ResolvedRecord> {
        self.files.get(&self.python.find(source_path, dotted)?)
    }
}

/// The module of a dotted prefix such as `a.b.`; a run of dots alone is a
/// relative package and keeps them all.
pub(in crate::linker) fn module_of(head: &str) -> &str {
    match head.strip_suffix('.') {
        Some(module) if !module.trim_start_matches('.').is_empty() => module,
        _ => head,
    }
}
