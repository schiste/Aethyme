//! Resolving import edges against the index.
//!
//! An import binds only to what its path names, by the rules of the
//! importer's language. A path that names nothing here stays unresolved:
//! there is no lookup by name alone.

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
        let import = FileImport::of(attrs, p.name())?;
        self.resolve_import(source_path, &import, &mut Seen::new())
    }

    /// `seen` is empty for a file's own import and holds the path taken when
    /// a re-export is being followed.
    pub(in crate::linker) fn resolve_import(
        &self,
        source_path: &str,
        import: &FileImport,
        seen: &mut Seen,
    ) -> Option<ResolvedRecord> {
        match Language::of(source_path) {
            Language::Script => self.resolve_script_import(source_path, import),
            Language::Python => self.resolve_python_import(source_path, import, seen),
            Language::Rust => self.resolve_rust_import(source_path, import, seen),
            Language::Php => self.resolve_php_import(import),
            Language::Other => None,
        }
    }
}
