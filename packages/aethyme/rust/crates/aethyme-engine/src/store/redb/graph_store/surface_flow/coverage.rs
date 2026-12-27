//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn coverage_tokens_for_task_class(
    task_class: &str,
) -> Vec<String> {
    let mut tokens = bounded_query_terms(&[task_class]);
    let lower = symbol_index_key(task_class);
    if lower.contains("auth") || lower.contains("token") || lower.contains("credential") {
        for token in ["auth", "token", "credential", "middleware", "route", "test"] {
            push_unique_string(&mut tokens, token.to_string());
        }
    }
    if lower.contains("route")
        || lower.contains("entrypoint")
        || lower.contains("ingress")
        || lower.contains("surface")
    {
        for token in ["route", "worker", "proxy", "webhook", "cli", "job"] {
            push_unique_string(&mut tokens, token.to_string());
        }
    }
    if lower.contains("config") {
        for token in ["config", "entrypoint", "middleware"] {
            push_unique_string(&mut tokens, token.to_string());
        }
    }
    if lower.contains("usage") || lower.contains("caller") || lower.contains("impact") {
        for token in ["route", "middleware", "auth", "test"] {
            push_unique_string(&mut tokens, token.to_string());
        }
    }
    tokens
}

pub(in crate::store::redb::graph_store) fn coverage_for_task_class_from<D: ReadableDatabase>(
    db: &D,
    task_class: &str,
) -> Result<TaskClassCoverage, GraphStoreError> {
    let tokens = coverage_tokens_for_task_class(task_class);
    let entrypoints = entrypoints_for_task_from(db, &tokens)?;
    let surface_paths = surface_paths_for_behavior_from(db, &tokens)?;
    let credential_flows = credential_flow_candidates_from(db, &tokens)?;
    let subsystems = subsystems_matching_from(db, &tokens)?;

    let mut tests = BTreeMap::new();
    for id in entrypoints
        .iter()
        .chain(credential_flows.iter())
        .take(10)
        .map(|candidate| candidate.node.id.as_str())
    {
        for test in tests_for_surface_or_symbol_from(db, id)? {
            tests.insert(test.id.clone(), test);
        }
    }
    for test in behavior_tests_for_task_from(db, &tokens)? {
        tests.insert(test.id.clone(), test);
    }
    let tests = tests.into_values().collect::<Vec<_>>();

    let mut missing = Vec::new();
    if entrypoints.is_empty() {
        missing.push("entrypoints".to_string());
    }
    if surface_paths.is_empty() {
        missing.push("surface_paths".to_string());
    }
    if credential_flows.is_empty()
        && tokens
            .iter()
            .any(|token| generic_credential_term(token.as_str()))
    {
        missing.push("credential_flows".to_string());
    }
    if tests.is_empty() {
        missing.push("behavior_tests".to_string());
    }

    Ok(TaskClassCoverage {
        task_class: task_class.to_string(),
        tokens,
        entrypoints,
        surface_paths,
        credential_flows,
        subsystems,
        tests,
        missing,
    })
}
