//! A name a file offers: defined in it, or imported into it from elsewhere.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn symbol_in(
        &self,
        file: &str,
        name: &str,
        seen: &mut Seen,
    ) -> Vec<ResolvedRecord> {
        if !seen.insert((file.to_string(), name.to_string())) {
            return Vec::new();
        }
        let mut hits = self.own_symbols(file, name);
        if !hits.is_empty() {
            return hits;
        }
        for import in self.imports.get(file).into_iter().flatten() {
            if import.binding == name {
                hits.extend(self.resolve_import(file, import, seen));
            } else if import.binding == "*"
                && let Some(target) = self.star_target(file, &import.path)
            {
                hits.extend(self.symbol_in(&target, name, seen));
            }
        }
        hits.sort_by(|left, right| left.node_id.cmp(&right.node_id));
        hits.dedup_by(|left, right| left.node_id == right.node_id);
        hits
    }

    pub(in crate::linker) fn own_symbols(&self, file: &str, name: &str) -> Vec<ResolvedRecord> {
        self.by_module_and_name
            .get(&(synthesize_module_name(file), name.to_string()))
            .into_iter()
            .flatten()
            .filter(|record| record.file == file && record.kind != NodeKind::Method)
            .cloned()
            .collect()
    }

    /// The file a `*` import of `file` reads from.
    fn star_target(&self, file: &str, path: &str) -> Option<String> {
        match Language::of(file) {
            Language::Python => self.python.find(file, module_of(path.strip_suffix('*')?)),
            Language::Rust => {
                let module = path.strip_suffix("::*")?;
                Some(self.rust.as_ref()?.file_of(file, module)?.to_string())
            }
            _ => None,
        }
    }
}

/// The only record, when there is exactly one.
pub(in crate::linker) fn unique(mut records: Vec<ResolvedRecord>) -> Option<ResolvedRecord> {
    (records.len() == 1).then(|| records.pop()).flatten()
}
