//! Compacting and comparing text.

use super::*;

pub fn analyze_usage_boundary_scope_first_redb(
    repo: &Path,
    store: &ReadOnlyGraphStore,
    scope: &str,
    searched_roots: &[String],
    include_methods: bool,
    budget_ms: Option<u64>,
    max_evidence_per_symbol: usize,
) -> Result<DeadCodeAnswer, String> {
    let canonical_repo = repo
        .canonicalize()
        .map_err(|error| format!("failed to resolve repo path {}: {error}", repo.display()))?;
    let scope = normalize_relative_path(scope);
    if scope.is_empty() {
        return Err("scope must be a non-empty repository-relative path".to_string());
    }
    let scope_path = canonical_repo.join(&scope);
    if !scope_path.exists() {
        return Err(format!("scope does not exist: {scope}"));
    }

    let roots = normalize_roots(searched_roots);
    let budget = ScanBudget::new(budget_ms);
    let evidence_limit = max_evidence_per_symbol.max(1);
    let mut degraded_reasons = vec![
        "scope_first_strategy".to_string(),
        "redb_seed_discovery".to_string(),
        "language_support_limited_to_php_for_scope_first_scan".to_string(),
    ];

    let seed_plan = collect_redb_usage_seed_plan(
        &canonical_repo,
        store,
        &scope,
        &roots,
        include_methods,
        &budget,
        &mut degraded_reasons,
    )?;
    let mut usage = vec![UsageEvidence::default(); seed_plan.symbols.len()];

    if !seed_plan.symbols.is_empty() && !budget.expired() {
        scan_source_files(
            &canonical_repo,
            &scope,
            &seed_plan.internal_source_files,
            &seed_plan.symbols,
            &mut usage,
            ScanZone::Internal,
            evidence_limit,
            &budget,
            &mut degraded_reasons,
        );
    }

    if !seed_plan.symbols.is_empty() && !budget.expired() {
        scan_source_files(
            &canonical_repo,
            &scope,
            &seed_plan.external_source_files,
            &seed_plan.symbols,
            &mut usage,
            ScanZone::External,
            evidence_limit,
            &budget,
            &mut degraded_reasons,
        );
    }

    if !seed_plan.symbols.is_empty() && !budget.expired() {
        scan_docs_config_files(
            &canonical_repo,
            &seed_plan.docs_config_files,
            &seed_plan.symbols,
            &mut usage,
            evidence_limit,
            &budget,
            &mut degraded_reasons,
        );
    }

    Ok(build_usage_boundary_answer(
        scope,
        roots,
        include_methods,
        seed_plan.symbols,
        usage,
        seed_plan.stats,
        degraded_reasons,
    ))
}
