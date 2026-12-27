//! TypeScript and JavaScript imports.

use super::*;

/// Extensions a specifier may omit, in the order TypeScript tries them.
const EXTENSIONS: [&str; 9] = [
    ".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs",
];

impl GlobalSymbolIndex {
    /// Only relative specifiers are resolved. A bare one names a package or
    /// a path alias this linker cannot read, so it stays unresolved.
    pub(in crate::linker) fn resolve_script_import(
        &self,
        source_path: &str,
        import: &FileImport,
    ) -> Option<ResolvedRecord> {
        if import.is_namespace {
            return self.script_file(source_path, &import.path).cloned();
        }
        if !import.is_named {
            return None;
        }
        // The module specifier precedes the final separator.
        let (module_part, symbol_part) = split_import_path(&import.path);
        let file = self.script_file(source_path, module_part)?;
        unique(self.own_symbols(&file.file, symbol_part))
    }

    fn script_file(&self, source_path: &str, specifier: &str) -> Option<&ResolvedRecord> {
        let path = normalize_relative_module_path(source_path, specifier)?;
        // `./util.js` in TypeScript source means `util.ts`.
        let written = [
            (".js", ".ts"),
            (".jsx", ".tsx"),
            (".mjs", ".mts"),
            (".cjs", ".cts"),
        ]
        .into_iter()
        .find_map(|(from, to)| Some(format!("{}{to}", path.strip_suffix(from)?)));
        written
            .into_iter()
            .chain([path.clone()])
            .chain(EXTENSIONS.map(|extension| format!("{path}{extension}")))
            .chain(EXTENSIONS.map(|extension| format!("{path}/index{extension}")))
            .find_map(|candidate| self.files.get(&candidate))
    }
}
