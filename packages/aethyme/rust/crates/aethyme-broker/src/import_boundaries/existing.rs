//! Forbidden imports that already exist.

use super::*;

/// The per-language coverage as text lines.
pub fn coverage_lines(coverage: &[LanguageScan]) -> Vec<String> {
    coverage
        .iter()
        .map(|scan| {
            format!(
                "{}: {} file(s) scanned, {} import(s), {} unresolved",
                scan.language, scan.files_scanned, scan.imports, scan.unresolved_imports
            )
        })
        .collect()
}

/// Measure the debt: every forbidden import in the current map.
pub fn existing_imports(
    main_root: &Path,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
) -> Result<ExistingImports, String> {
    let _span = phase_telemetry::span("review_boundary_imports_existing");
    let locator = main_graph::locate_in(main_root, root_override)?;
    let loaded = main_graph::load_for(locator)?.ok_or_else(|| {
        "no main import map has been built yet (`aethyme broker advanced main-graph build`)"
            .to_string()
    })?;
    let mut total = 0usize;
    let mut directions: BTreeMap<String, usize> = BTreeMap::new();
    let mut examples = Vec::new();
    for file in &loaded.map.files {
        if !starts_a_forbidden_direction(policy, &file.path) {
            continue;
        }
        let mut seen: BTreeSet<ForbiddenImport> = BTreeSet::new();
        for (target, kind, spec) in imports_of(&loaded.map, &file.path) {
            for (from_group, to_group) in forbidden_pairs(policy, &file.path, &target) {
                seen.insert(ForbiddenImport {
                    from: file.path.clone(),
                    to: target.clone(),
                    from_group,
                    to_group,
                    kind: kind_name(kind).to_string(),
                    spec: spec.clone(),
                });
            }
        }
        for import in seen {
            total += 1;
            *directions
                .entry(format!("{} -> {}", import.from_group, import.to_group))
                .or_default() += 1;
            if examples.len() < MAX_LISTED {
                examples.push(import);
            }
        }
    }
    Ok(ExistingImports {
        map_commit: loaded.graph.meta.commit.clone(),
        commits_behind: loaded.commits_behind,
        forbid: policy.forbid_imports.clone(),
        total,
        directions,
        examples,
        coverage: scan_languages(
            &loaded.map,
            loaded
                .map
                .files
                .iter()
                .map(|file| file.path.as_str())
                .filter(|path| starts_a_forbidden_direction(policy, path)),
        ),
        warnings: unsupported_warnings(policy, &loaded.map),
    })
}
