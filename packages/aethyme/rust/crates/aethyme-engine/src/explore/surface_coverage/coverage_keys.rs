//! Modification times of the store and its fragments.

pub(in crate::explore) fn unindexed_source_paths(
    source_paths: &[String],
    indexed_paths: &[String],
) -> Vec<String> {
    let indexed_keys: std::collections::BTreeSet<String> = indexed_paths
        .iter()
        .flat_map(|path| surface_path_coverage_keys(path))
        .collect();
    source_paths
        .iter()
        .filter(|path| {
            let source_keys = surface_path_coverage_keys(path);
            !source_keys.iter().any(|key| indexed_keys.contains(key))
        })
        .cloned()
        .collect()
}

pub(in crate::explore) fn surface_path_coverage_keys(path: &str) -> Vec<String> {
    let logical = surface_logical_path(path);
    let mut keys = vec![logical.clone()];
    if let Some(stem) = strip_known_source_extension(&logical) {
        keys.push(stem);
    }
    keys.sort();
    keys.dedup();
    keys
}

pub(in crate::explore) fn surface_logical_path(path: &str) -> String {
    let lowered = path.to_ascii_lowercase();
    if let Some(indexed_module) = lowered.strip_prefix("_index/") {
        indexed_module.trim_end_matches(".ndjson").replace('.', "/")
    } else {
        lowered.trim_end_matches(".bin").to_string()
    }
}

pub(in crate::explore) fn strip_known_source_extension(path: &str) -> Option<String> {
    const SOURCE_EXTENSIONS: &[&str] = &[
        ".cs", ".go", ".java", ".js", ".jsx", ".mjs", ".php", ".py", ".rb", ".rs", ".swift", ".ts",
        ".tsx",
    ];
    SOURCE_EXTENSIONS
        .iter()
        .find_map(|extension| path.strip_suffix(extension).map(str::to_string))
}
