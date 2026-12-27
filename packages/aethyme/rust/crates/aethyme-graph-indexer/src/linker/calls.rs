//! Resolving call edges against the index.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn resolve_calls_edge(
        &self,
        source_path: &str,
        placeholder: &Node,
        local_import_bindings: &HashMap<String, Vec<ResolvedRecord>>,
    ) -> Option<ResolvedRecord> {
        let Node::UnresolvedSymbol(p) = placeholder else {
            return None; // Caller error — fail closed.
        };
        let name = p.name();
        if name.starts_with('.') || name == "*" {
            return None;
        }

        if let Some(target) = unique_import_binding(local_import_bindings, name)
            && is_call_target_kind(target.kind)
        {
            return Some(target);
        }

        if let Some(target) =
            self.resolve_local_namespace_call(source_path, name, local_import_bindings)
        {
            return Some(target);
        }

        if !name.contains('.') {
            let module = synthesize_module_name(source_path);
            return self.unique_call_target(&module, name, |file| file == source_path);
        }

        None
    }

    fn resolve_local_namespace_call(
        &self,
        source_path: &str,
        name: &str,
        local_import_bindings: &HashMap<String, Vec<ResolvedRecord>>,
    ) -> Option<ResolvedRecord> {
        let (module_part, symbol_part) = name.rsplit_once('.')?;
        if module_part.is_empty() || symbol_part.is_empty() {
            return None;
        }
        // The longest bound prefix of the receiver.
        let (root, root_target) = std::iter::successors(Some(module_part), |prefix| {
            prefix.rsplit_once('.').map(|(shorter, _)| shorter)
        })
        .find_map(|prefix| {
            Some((
                prefix,
                unique_import_binding(local_import_bindings, prefix)?,
            ))
        })?;
        if !is_namespace_target_kind(root_target.kind) {
            return None;
        }
        let module = call_module_from_import_binding(module_part, root, &root_target)?;
        let language = Language::of(source_path);
        self.unique_call_target(&module, symbol_part, |file| Language::of(file) == language)
    }

    fn unique_call_target(
        &self,
        module: &str,
        symbol: &str,
        accepts: impl Fn(&str) -> bool,
    ) -> Option<ResolvedRecord> {
        let hits = self
            .by_module_and_name
            .get(&(module.to_string(), symbol.to_string()))?;
        let callable_hits = hits
            .iter()
            .filter(|record| is_call_target_kind(record.kind) && accepts(&record.file))
            .collect::<Vec<_>>();
        if callable_hits.len() == 1 {
            return Some(callable_hits[0].clone());
        }
        None
    }
}
