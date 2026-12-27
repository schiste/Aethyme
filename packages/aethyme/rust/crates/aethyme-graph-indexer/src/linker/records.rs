//! Which symbol records can be targets.

use super::*;

pub(in crate::linker) fn is_call_target_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Function | NodeKind::Class | NodeKind::Method
    )
}

pub(in crate::linker) fn is_namespace_target_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::File | NodeKind::Module | NodeKind::Package)
}

pub(in crate::linker) fn symbol_record_to_resolved(record: &SymbolRecord) -> ResolvedRecord {
    ResolvedRecord {
        module: record.module.to_string(),
        symbol: record.symbol.to_string(),
        kind: record.kind,
        node_id: record.node_id.clone(),
        file: record.file.to_string(),
    }
}

/// Mirror of `pipeline::synthesize_module_name`. Kept local to avoid
/// crossing the linker's "input is only the on-disk graph store"
/// boundary (the linker doesn't depend on the indexer's filesystem
/// walker — it works purely off what's been written).
pub(crate) fn synthesize_module_name(source_path: &str) -> String {
    let without_ext = source_path
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(source_path);
    without_ext.replace('/', ".")
}
