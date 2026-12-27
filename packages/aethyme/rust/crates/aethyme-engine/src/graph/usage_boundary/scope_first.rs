//! Compacting and comparing text.

use super::*;

pub fn analyze_usage_boundary_scope_first(
    repo: &Path,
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
        "language_support_limited_to_php_for_scope_first_scan".to_string(),
    ];
    let mut stats = ScanStats::default();

    let scope_files = collect_files(
        &canonical_repo,
        &scope_path,
        FileSet::Source,
        Some(&scope),
        &budget,
        &mut stats,
        &mut degraded_reasons,
    )?;
    let symbols = collect_scope_symbols(
        &canonical_repo,
        &scope,
        &scope_files,
        include_methods,
        &budget,
        &mut degraded_reasons,
    );
    let mut usage = vec![UsageEvidence::default(); symbols.len()];

    if !symbols.is_empty() && !budget.expired() {
        scan_source_files(
            &canonical_repo,
            &scope,
            &scope_files,
            &symbols,
            &mut usage,
            ScanZone::Internal,
            evidence_limit,
            &budget,
            &mut degraded_reasons,
        );
    }

    if !symbols.is_empty() && !budget.expired() {
        let external_roots = root_paths(&canonical_repo, &roots, &mut degraded_reasons);
        for root in external_roots {
            if budget.expired() {
                degraded_reasons.push("budget_exceeded_before_external_scan_completed".to_string());
                break;
            }
            let files = collect_files(
                &canonical_repo,
                &root,
                FileSet::Source,
                None,
                &budget,
                &mut stats,
                &mut degraded_reasons,
            )?;
            let external_files = files
                .into_iter()
                .filter(|path| {
                    let relative = relative_path(&canonical_repo, path);
                    !is_inside_boundary(&relative, &scope) && !is_excluded_relative_path(&relative)
                })
                .collect::<Vec<_>>();
            scan_source_files(
                &canonical_repo,
                &scope,
                &external_files,
                &symbols,
                &mut usage,
                ScanZone::External,
                evidence_limit,
                &budget,
                &mut degraded_reasons,
            );
        }
    }

    if !symbols.is_empty() && !budget.expired() {
        let docs_roots = root_paths(&canonical_repo, &roots, &mut degraded_reasons);
        for root in docs_roots {
            if budget.expired() {
                degraded_reasons
                    .push("budget_exceeded_before_docs_config_scan_completed".to_string());
                break;
            }
            let files = collect_files(
                &canonical_repo,
                &root,
                FileSet::DocsConfig,
                None,
                &budget,
                &mut stats,
                &mut degraded_reasons,
            )?;
            let external_files = files
                .into_iter()
                .filter(|path| {
                    let relative = relative_path(&canonical_repo, path);
                    !is_inside_boundary(&relative, &scope) && !is_excluded_relative_path(&relative)
                })
                .collect::<Vec<_>>();
            scan_docs_config_files(
                &canonical_repo,
                &external_files,
                &symbols,
                &mut usage,
                evidence_limit,
                &budget,
                &mut degraded_reasons,
            );
        }
    }

    Ok(build_usage_boundary_answer(
        scope,
        roots,
        include_methods,
        symbols,
        usage,
        stats,
        degraded_reasons,
    ))
}
