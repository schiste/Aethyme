//! Compacting and comparing text.

use super::*;

pub(super) fn collect_redb_usage_seed_plan(
    repo: &Path,
    store: &ReadOnlyGraphStore,
    scope: &str,
    roots: &[String],
    include_methods: bool,
    budget: &ScanBudget,
    degraded_reasons: &mut Vec<String>,
) -> Result<UsageBoundarySeedPlan, String> {
    let mut source_files = BTreeSet::new();
    let mut internal_source_files = BTreeSet::new();
    let mut external_source_files = BTreeSet::new();
    let mut docs_config_files = BTreeSet::new();
    let mut class_by_id = BTreeMap::new();
    let mut seed_ids = BTreeSet::new();

    let scope_prefix = path_index_prefix(repo, scope);
    let scope_nodes = redb_nodes_under_path(store, &scope_prefix, degraded_reasons)?;
    for node in &scope_nodes {
        seed_ids.insert(node.id().to_string());
        if let StoredNode::Class(class) = node {
            class_by_id.insert(class.id.to_string(), class.clone());
        }
        if let Some(path) = source_scan_path(node)
            && is_inside_boundary(&path, scope)
        {
            internal_source_files.insert(path.clone());
            source_files.insert(path);
        }
    }

    let functions = store
        .functions_under_path(&scope_prefix)
        .map_err(|error| format!("redb functions_under_path failed for {scope}: {error}"))?;
    let mut symbols = Vec::new();
    for function in functions {
        if budget.expired() {
            degraded_reasons.push("budget_exceeded_while_extracting_scope_symbols".to_string());
            break;
        }
        if !is_inside_boundary(function.file_path.as_str(), scope)
            || !is_php_source_path(function.file_path.as_str())
        {
            continue;
        }
        let Some(exposure_kind) =
            classify_usage_boundary_exposure(&function, include_methods, degraded_reasons)
        else {
            continue;
        };
        let parent_class = parent_class_for_function(store, &function, &mut class_by_id)?;
        let class_kind = parent_class.as_ref().and_then(class_kind);
        let parent_class_name = parent_class.map(|class| class.name.to_string());
        seed_ids.insert(function.id.to_string());
        internal_source_files.insert(function.file_path.to_string());
        source_files.insert(function.file_path.to_string());
        symbols.push(ScopedSymbol {
            fact: FunctionFact {
                id: function.id.to_string(),
                name: function.name.to_string(),
                qualified_name: qualified_name_for_usage_boundary(
                    &function,
                    parent_class_name.as_deref(),
                ),
                defined_in: function.file_path.to_string(),
                line: function.line,
                language: function.language.to_string(),
                parent_class: parent_class_name,
                exposure_kind,
            },
            class_kind,
        });
    }
    sort_usage_boundary_symbols(&mut symbols);

    collect_adjacency_candidate_paths(
        store,
        &seed_ids,
        scope,
        roots,
        &mut source_files,
        &mut internal_source_files,
        &mut external_source_files,
        &mut docs_config_files,
        degraded_reasons,
    )?;
    collect_root_candidate_paths(
        repo,
        store,
        scope,
        roots,
        &mut source_files,
        &mut internal_source_files,
        &mut external_source_files,
        &mut docs_config_files,
        degraded_reasons,
    )?;

    let mut stats = ScanStats {
        source_files: source_files.len(),
        docs: 0,
        configs: 0,
    };
    for path in &docs_config_files {
        if has_extension(Path::new(path), DOC_EXTENSIONS) {
            stats.docs += 1;
        } else {
            stats.configs += 1;
        }
    }

    let mut internal_source_files = relative_paths_to_full(repo, internal_source_files);
    let mut external_source_files = relative_paths_to_full(repo, external_source_files);
    let mut docs_config_files = relative_paths_to_full(repo, docs_config_files);
    rank_usage_boundary_scan_files(repo, &mut internal_source_files);
    rank_usage_boundary_scan_files(repo, &mut external_source_files);
    rank_usage_boundary_scan_files(repo, &mut docs_config_files);

    Ok(UsageBoundarySeedPlan {
        symbols,
        internal_source_files,
        external_source_files,
        docs_config_files,
        stats,
    })
}
