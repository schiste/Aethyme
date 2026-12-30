//! Response building: turning graph, symbol, text, filename and call-site
//! evidence into the answer-json envelope, plus output budgets, output
//! adapters and verification steps.

use super::*;

mod anchor_items;
use anchor_items::anchor_answer_items;
mod merge;
use merge::merge_answer_items;
mod hints;
use hints::append_navigation_hints;
mod trust;
use trust::assess_trust;
mod checks;
use checks::debug_check_answers;
mod adapters;
mod budget;
mod budget_items;
mod symbol_files;
mod text_match;
mod verification;
pub(super) use adapters::build_output_adapters;
pub(super) use budget::{
    AGENT_OUTPUT_MAX_EVIDENCE_ARRAY_ITEMS, AGENT_OUTPUT_MAX_LINE_REFS,
    AGENT_OUTPUT_MAX_MATCHED_QUERIES, AGENT_OUTPUT_MAX_MATCHED_TERMS,
    AGENT_OUTPUT_MAX_MISSING_SURFACES, AGENT_OUTPUT_MAX_RANKING_SIGNALS, AGENT_OUTPUT_MAX_SYMBOLS,
    agent_output_profile, apply_agent_output_budget, apply_agent_tail_budget, cap_vec,
};
pub(super) use budget_items::{budget_answer_item, response_with_output_estimate};
pub(super) use symbol_files::{
    bucket_confidence, build_symbol_file_items, merge_symbol_search_evidence,
};
pub(super) use text_match::contains_any_text;
pub(super) use verification::build_verification_steps;

/// Translate the redb task-localize view into the answer-json
/// envelope the agent contract expects.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn build_response(
    request: &str,
    intent: Intent,
    intent_source: IntentSource,
    view: &serde_json::Value,
    symbol_matches: &SymbolBatchResults,
    text_items: &[AnswerItem],
    filename_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    params: &ExploreParams,
    observability: serde_json::Value,
) -> ExploreResponse {
    build_response_with_surface_flow(
        request,
        intent,
        intent_source,
        view,
        symbol_matches,
        text_items,
        filename_items,
        callsite_items,
        &SurfaceFlowExploreEvidence::default(),
        params,
        observability,
    )
}

/// Translate the redb task-localize view into the answer-json
/// envelope the agent contract expects. Surface/Flow evidence feeds the
/// observability and degraded-reason signals only; it does not rank answers.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_response_with_surface_flow(
    request: &str,
    intent: Intent,
    intent_source: IntentSource,
    view: &serde_json::Value,
    symbol_matches: &SymbolBatchResults,
    text_items: &[AnswerItem],
    filename_items: &[AnswerItem],
    callsite_items: &[AnswerItem],
    surface_flow: &SurfaceFlowExploreEvidence,
    params: &ExploreParams,
    observability: serde_json::Value,
) -> ExploreResponse {
    let anchors = view
        .get("anchors")
        .and_then(|a| a.get("anchors"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let scope = view.get("scope");
    let in_scope_files: Vec<String> = scope
        .and_then(|s| s.get("in_scope_files"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let in_scope_areas: Vec<String> = scope
        .and_then(|s| s.get("in_scope_areas"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let (anchor_items, mut nav_hints) = anchor_answer_items(&anchors);

    let symbol_items = build_symbol_file_items(symbol_matches, params.max_symbol_files);
    let mut answers = merge_answer_items(
        params,
        &symbol_items,
        text_items,
        callsite_items,
        &anchor_items,
        &in_scope_files,
    );

    append_navigation_hints(&mut nav_hints, &answers, &in_scope_areas, filename_items);

    // Cap answer count after dedup so we hit the user's intent for
    // `max_answer_items` exactly.
    answers.truncate(params.max_answer_items);

    let mut output_budget = OutputBudgetReport::default();
    if agent_output_profile(params) {
        apply_agent_output_budget(&mut answers, &mut nav_hints, &mut output_budget);
    }

    let answer_count = answers.len();
    let navigation_hint_count = nav_hints.len();

    // Confidence summary: trivial bucketing on the answer items.
    let answer_summary = bucket_confidence(&answers);

    // Trust policy. Tightens as more evidence sources land:
    //
    //   session 1: anchors + scope only          → needs_verification
    //   session 2: + symbol search                → answer_candidate when
    //                                              ≥2 distinct query terms
    //                                              matched in the same file
    //   session 3 (this commit):
    //              + source-text + corroboration → answer_candidate raised
    //                                              when text + symbol agree
    //                                              on the same file (the
    //                                              strongest signal short
    //                                              of running the test
    //                                              suite); weaker shapes
    //                                              degrade gracefully.
    //   session 4+: callsite expansion            → tighter still
    let mut trust_policy = assess_trust(
        &answers,
        &nav_hints,
        &symbol_items,
        text_items,
        callsite_items,
    );
    let mut degraded_reasons = explore_degraded_ranking_reasons(
        request,
        &trust_policy,
        &answers,
        &nav_hints,
        &symbol_items,
        text_items,
        callsite_items,
        surface_flow,
        &observability,
    );
    trust_policy.degraded = !degraded_reasons.is_empty();

    let status = if answers.is_empty() && nav_hints.is_empty() {
        "degraded"
    } else {
        "complete"
    };

    let mut next_actions = if answers.is_empty() && nav_hints.is_empty() {
        vec![
            "Refine the request — graph navigation found no anchors.".into(),
            "Try a more specific keyword from the codebase domain.".into(),
        ]
    } else {
        vec![
            "Read the top answer[] item to verify it matches the task.".into(),
            "If unsure, run `aethyme explore --detail standard` for richer \
             evidence (symbol search + source-text)."
                .into(),
        ]
    };

    // Compute fields that need by-ref reads BEFORE moving the values
    // into the response struct.
    let safe_to_use_as_answer = trust_policy.safe_to_use_as_answer;
    let safe_to_use_as_navigation = trust_policy.safe_to_use_as_navigation;
    let mut verification_steps =
        build_verification_steps(&answers, &nav_hints, &trust_policy, text_items);

    // Build output_adapters and resolved_parameters only when the
    // caller has asked for the explicit full profile. `--show-observability`
    // in compact/standard now emits a compact trust/coverage block instead
    // of the full debug envelope; agents need safety, coverage, and warnings on
    // the first call, not adapters and long path-hint arrays.
    let full_profile = matches!(params.detail, Detail::Full);

    // At the agent-facing profile, truncate tail arrays to keep the first
    // Explore call under the command-output budget. Full detail remains the
    // deliberate escape hatch for exhaustive debugging.
    if agent_output_profile(params) {
        apply_agent_tail_budget(
            &mut degraded_reasons,
            &mut verification_steps,
            &mut next_actions,
            &mut output_budget,
        );
    }

    let output_adapters = if full_profile {
        Some(build_output_adapters(
            &answers,
            &nav_hints,
            &next_actions,
            &verification_steps,
            params.detail,
        ))
    } else {
        None
    };
    let resolved_parameters = if full_profile {
        Some(params.to_json())
    } else {
        None
    };
    let observability = if full_profile {
        Some(enrich_explore_observability(
            observability,
            request,
            &trust_policy,
            &degraded_reasons,
            &answers,
            &nav_hints,
            &symbol_items,
            text_items,
            callsite_items,
            surface_flow,
        ))
    } else if params.show_observability {
        Some(compact_explore_observability(
            observability,
            request,
            &trust_policy,
            &degraded_reasons,
            &answers,
            &nav_hints,
            &symbol_items,
            text_items,
            callsite_items,
            surface_flow,
        ))
    } else {
        None
    };

    debug_check_answers(&answers, params);

    let response = ExploreResponse {
        schema_version: "aethyme-explore-v1",
        mode: "explore",
        intent: intent.as_str(),
        intent_source: intent_source.as_str(),
        status,
        request: ExploreRequest {
            raw: request.to_string(),
            parameters: serde_json::Value::Object(serde_json::Map::new()),
        },
        answer: answers,
        navigation_hints: nav_hints,
        more_files: Vec::new(),
        documents: Vec::new(),
        excluded: Vec::new(),
        // `ambiguous` and `subsystems` stay in the envelope because
        // cross-process readers (`explore-summary`, `verify-targets`, the
        // eval harness) read them. The task-localization path has no
        // producer for either; the bounded source fallback fills
        // `subsystems` when the graph is unavailable.
        ambiguous: Vec::new(),
        subsystems: Vec::new(),
        evidence: Evidence {
            answer_count,
            navigation_hint_count,
            excluded_count: 0,
        },
        confidence: Confidence {
            // Aggregate "overall" confidence is intentionally None for the
            // task/behavior path: each AnswerItem carries its own
            // confidence, and a single weighted aggregate would obscure
            // the distinction between "one strong + four weak" and "five
            // medium." Consumers should read per-item confidence + the
            // trust_policy verdict.
            overall: None,
            answer_summary,
            excluded_summary: ConfidenceSummary::default(),
            analyzed_summary: serde_json::json!({}),
        },
        safe_to_use_as_answer,
        safe_to_use_as_navigation,
        trust_policy,
        degraded_reasons,
        verification_steps,
        next_actions,
        available_specialized_intents: vec!["behavior_localization_query", "usage_boundary_query"],
        output_chars_estimate: 0,
        truncated: output_budget.truncated,
        output_adapters,
        resolved_parameters,
        observability,
    };
    response_with_output_estimate(response)
}

#[derive(Debug, Default)]
pub(super) struct OutputBudgetReport {
    pub(super) truncated: bool,
}

#[cfg(test)]
mod tests;
