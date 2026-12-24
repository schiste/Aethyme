//! The primary areas of a pack.

use super::*;

pub fn build_context_pack(root: &Path, map: &RepositoryMap, task: TaskInput) -> ContextPack {
    let anchor_limit = if task.kind.is_explain_repo() { 5 } else { 3 };
    let scope_limit = if task.kind.is_explain_repo() { 8 } else { 5 };
    let anchors = resolve_anchors(map, &task, anchor_limit);
    let anchor_targets: Vec<String> = anchors.iter().map(|anchor| anchor.id.clone()).collect();
    let navigation = navigation_order(&anchors);
    let overview = if task.kind.is_explain_repo() {
        build_repo_overview(map, &repo_overview_seed(map))
    } else {
        Default::default()
    };
    let signals = evaluate_graph_signals(map);
    let (mut dependencies, mut impact) = if task.kind.is_explain_repo() {
        (
            overview_dependencies(map, &overview),
            overview_impact(map, &overview),
        )
    } else {
        let primary_areas = primary_area_names(map, &anchors);
        (
            focused_dependencies(map, &anchor_targets, &primary_areas),
            focused_impact(map, &anchor_targets, &primary_areas),
        )
    };

    dependencies.sort();
    dependencies.dedup();
    impact.sort();
    impact.dedup();

    // Spreading activation: seed from anchors, propagate with task-specific hormone profile
    let profile = hormone_profile(&task.kind);
    let activation_map = spread_activation(map, &anchors, &profile);
    let activated_set = activation_map.activated_set(0.1);

    let in_scope = build_in_scope(map, &anchors, scope_limit);
    let out_of_scope = build_out_of_scope_activated(map, &anchors, &task.kind, &activated_set);

    // Filter risk_flags to only those whose scope matches an activated node or anchor file
    let anchor_files: std::collections::HashSet<String> = anchors
        .iter()
        .filter_map(|anchor| anchor.file.clone())
        .collect();
    let filtered_risk_flags: Vec<_> = map
        .risk_flags
        .iter()
        .filter(|risk| activated_set.contains(&risk.scope) || anchor_files.contains(&risk.scope))
        .cloned()
        .collect();

    let activation_summary = Some(ActivationSummary {
        activated_node_count: activation_map.activations.len(),
        max_depth_reached: activation_map.max_depth_reached,
        top_activated: activation_map.top_activated(10),
    });

    let budget = Budget {
        max_anchors: anchor_limit,
        max_files: scope_limit,
        ..Default::default()
    };
    let snippets = select_snippets(root, map, &anchors, &budget);

    let anchor_confidence = if anchors.is_empty() {
        0.0
    } else if task.kind.is_explain_repo() && anchors.len() >= 3 {
        0.85
    } else {
        0.75
    };
    let scope_confidence = if in_scope.files.is_empty() && in_scope.areas.is_empty() {
        0.0
    } else if task.kind.is_explain_repo() && !in_scope.areas.is_empty() {
        0.8
    } else {
        0.70
    };

    let mut pack = ContextPack {
        task,
        summary: crate::context_pack::PackSummary {
            snapshot: crate::context_pack::PackSnapshot {
                languages: map.snapshot.languages.clone(),
                top_level_dirs: map.snapshot.top_level_dirs.clone(),
                readme_path: map.snapshot.readme_path.clone(),
            },
            files_count: map.snapshot.files.len(),
            functions_count: map.functions.len(),
            classes_count: map.classes.len(),
            docs_count: map.docs.len(),
            configs_count: map
                .configs
                .iter()
                .filter(|config| config.value.is_none())
                .count(),
        },
        signals,
        overview,
        anchors,
        in_scope,
        out_of_scope,
        dependencies,
        impact,
        snippets,
        file_contents: Vec::new(),
        risk_flags: filtered_risk_flags,
        navigation_order: navigation,
        budget,
        confidence: crate::context_pack::Confidence {
            anchor_confidence,
            scope_confidence,
        },
        activation_summary,
    };
    pack.sort();
    pack
}

pub fn build_context_pack_with_content(
    root: &Path,
    map: &RepositoryMap,
    task: TaskInput,
    content_budget: usize,
) -> ContextPack {
    let mut pack = build_context_pack(root, map, task);
    pack.budget.content_budget = content_budget;
    pack.file_contents = read_file_contents(
        root,
        &pack.anchors,
        &pack.in_scope,
        &pack.snippets,
        &pack.budget,
    );
    pack
}
