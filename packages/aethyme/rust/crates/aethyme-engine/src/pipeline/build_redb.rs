//! The primary areas of a pack.

use super::*;

pub fn build_context_pack_redb(
    root: &Path,
    store: &ReadOnlyGraphStore,
    task: TaskInput,
) -> Result<ContextPack, GraphStoreError> {
    let anchor_limit = if task.kind.is_explain_repo() { 5 } else { 3 };
    let scope_limit = if task.kind.is_explain_repo() { 8 } else { 5 };
    let budget = Budget {
        max_anchors: anchor_limit,
        max_files: scope_limit,
        ..Default::default()
    };
    let inputs = build_context_pack_inputs_redb(root, store, &task, &budget)?;
    Ok(inputs.into_context_pack(task, budget))
}

pub fn build_context_pack_with_content_redb(
    root: &Path,
    store: &ReadOnlyGraphStore,
    task: TaskInput,
    content_budget: usize,
) -> Result<ContextPack, GraphStoreError> {
    let mut pack = build_context_pack_redb(root, store, task)?;
    pack.budget.content_budget = content_budget;
    pack.file_contents = read_file_contents(
        root,
        &pack.anchors,
        &pack.in_scope,
        &pack.snippets,
        &pack.budget,
    );
    Ok(pack)
}

pub fn build_context_pack_inputs_redb(
    root: &Path,
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
    budget: &Budget,
) -> Result<ContextPackInputs, GraphStoreError> {
    let summary_overview = overview_v2_all_redb(store)?;
    let summary = pack_summary_redb(&summary_overview);
    let anchors = resolve_anchors_redb(store, task, budget.max_anchors)?;
    let navigation = task_navigation_order_redb(store, task, &anchors)?;
    let signals = evaluate_graph_signals_redb(store)?;
    let overview = if task.kind.is_explain_repo() {
        let view = graph_overview_view_redb(store)?;
        RepoOverview {
            overview_docs: view.overview_docs,
            code_areas: view.code_areas,
            reference_areas: view.reference_areas,
            subareas: view.subareas,
            entrypoints: view.entrypoints,
            key_configs: view.key_configs,
            representative_code_files: view.representative_code_files,
            representative_docs: view.representative_docs,
        }
    } else {
        Default::default()
    };

    let primary_areas = primary_area_names_redb(store, &anchors)?;
    let (mut dependencies, mut impact) = if task.kind.is_explain_repo() {
        (
            overview_dependencies_redb(store, &overview)?,
            overview_impact_redb(&overview),
        )
    } else {
        (
            focused_dependencies_redb(store, &anchors, &primary_areas)?,
            focused_impact_redb(store, &anchors, &primary_areas)?,
        )
    };
    dependencies.sort();
    dependencies.dedup();
    impact.sort();
    impact.dedup();

    let profile = hormone_profile(&task.kind);
    let activation_map = spread_activation_redb(store, &anchors, &profile)?;
    let activated_set = activation_map.activated_set(0.1);
    let in_scope = build_in_scope_redb(store, &anchors, budget.max_files)?;
    let out_of_scope =
        build_out_of_scope_activated_redb(store, &anchors, &task.kind, &activated_set)?;
    let risk_flags = filtered_risk_flags_redb(store, &anchors, &activated_set)?;
    let activation_summary = Some(ActivationSummary {
        activated_node_count: activation_map.activations.len(),
        max_depth_reached: activation_map.max_depth_reached,
        top_activated: activation_map.top_activated(10),
    });
    let snippets = select_snippets_redb(root, store, &anchors, budget)?;

    Ok(ContextPackInputs {
        summary,
        signals,
        overview,
        anchors,
        in_scope,
        out_of_scope,
        dependencies,
        impact,
        snippets,
        risk_flags,
        navigation_order: navigation,
        activation_summary,
    })
}
