//! Compacting and comparing text.

use super::*;

pub(super) fn classify_usage_boundary_exposure(
    function: &FunctionNode,
    include_methods: bool,
    degraded_reasons: &mut Vec<String>,
) -> Option<ExposureKind> {
    if is_ignored_symbol_name(function.name.as_str()) {
        return None;
    }
    if let Some(exposure) = classify_exposure(function, include_methods) {
        return Some(exposure);
    }

    if include_methods
        && function.language.eq_ignore_ascii_case("php")
        && function.parent_class_id.is_some()
        && function.signature.trim().is_empty()
    {
        degraded_reasons.push(format!(
            "redb_missing_function_signature_for_visibility:{}:{}",
            function.file_path, function.line
        ));
    }
    None
}

pub(super) fn sort_usage_boundary_symbols(symbols: &mut [ScopedSymbol]) {
    symbols.sort_by(|left, right| {
        left.fact
            .defined_in
            .cmp(&right.fact.defined_in)
            .then_with(|| left.fact.line.cmp(&right.fact.line))
            .then_with(|| left.fact.name.cmp(&right.fact.name))
    });
}

pub(super) fn rank_usage_boundary_scan_files(repo: &Path, files: &mut [PathBuf]) {
    files.sort_by(|left, right| {
        relative_path(repo, left)
            .cmp(&relative_path(repo, right))
            .then_with(|| left.cmp(right))
    });
}

pub(super) fn qualified_name_for_usage_boundary(
    function: &FunctionNode,
    parent_class_name: Option<&str>,
) -> String {
    if let Some(class_name) = parent_class_name {
        format!("{class_name}::{}", function.name)
    } else {
        function.name.to_string()
    }
}
