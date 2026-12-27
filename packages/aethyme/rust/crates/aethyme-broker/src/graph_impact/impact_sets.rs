//! The impact set, missing edges and risk hints.

use super::*;

pub(super) fn impact_set(
    lookup: &GraphImpactLookup,
    changed_files: &[String],
    mode: GraphImpactMode,
) -> GraphImpactSet {
    let mut direct = BTreeSet::new();
    let mut transitive = BTreeSet::new();
    for chain in &lookup.chains {
        if chain.depth <= 1 {
            direct.insert(chain.caller_file.clone());
        } else {
            transitive.insert(chain.caller_file.clone());
        }
    }
    let mut impact = GraphImpactSet {
        direct: direct.into_iter().collect(),
        transitive: transitive.into_iter().collect(),
        ..GraphImpactSet::default()
    };
    let all = lookup
        .impacted_paths
        .iter()
        .cloned()
        .chain(changed_files.iter().cloned())
        .collect::<BTreeSet<_>>();
    let impacted_paths = lookup
        .impacted_paths
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    match mode {
        GraphImpactMode::Calls => impact.callers = impacted_paths,
        GraphImpactMode::Imports => impact.importers = impacted_paths,
        GraphImpactMode::Documents => impact.documents = impacted_paths,
    }
    for path in all {
        if is_test_path(&path) {
            impact.tests.push(path.clone());
        }
        if is_config_path(&path) {
            impact.configs.push(path.clone());
        }
        if is_manifest_path(&path) {
            impact.manifests.push(path);
        }
    }
    // Explicit graph evidence is authoritative even when a test file has an
    // unusual path that the legacy filename classifier does not recognize.
    impact.tests.extend(lookup.test_paths.iter().cloned());
    impact.tests.sort();
    impact.tests.dedup();
    impact.configs.sort();
    impact.manifests.sort();
    impact
}

pub(super) fn missing_edge_kinds(coverage: &GraphCoverage, mode: GraphImpactMode) -> Vec<String> {
    // A missing key is not evidence of a complete zero count; coverage must
    // explicitly report each required relationship kind, including zero.
    let required: &[&str] = if mode == GraphImpactMode::Documents {
        &["documents"]
    } else {
        &[mode.as_str(), "tests"]
    };
    required
        .iter()
        .copied()
        .filter(|wanted| {
            !coverage
                .edge_counts_by_kind
                .keys()
                .any(|kind| kind.eq_ignore_ascii_case(wanted))
        })
        .map(str::to_string)
        .collect()
}

pub(super) fn risk_hints(
    changed_files: &[String],
    impact: &GraphImpactSet,
) -> GraphImpactRiskHints {
    let paths = changed_files
        .iter()
        .chain(impact.direct.iter())
        .chain(impact.transitive.iter())
        .chain(impact.callers.iter())
        .chain(impact.importers.iter())
        .chain(impact.tests.iter())
        .chain(impact.configs.iter())
        .chain(impact.manifests.iter())
        .map(|path| path.to_ascii_lowercase())
        .collect::<Vec<_>>();
    let security_surface = paths.iter().any(|path| {
        [
            "security",
            "auth",
            "crypto",
            "secret",
            "credential",
            "permission",
            "identity",
        ]
        .iter()
        .any(|token| path.contains(token))
    });
    let runtime_surface = paths.iter().any(|path| {
        matches!(
            Path::new(path)
                .extension()
                .and_then(|extension| extension.to_str()),
            Some(
                "rs" | "py"
                    | "js"
                    | "jsx"
                    | "ts"
                    | "tsx"
                    | "go"
                    | "java"
                    | "kt"
                    | "c"
                    | "cc"
                    | "cpp"
                    | "h"
                    | "hpp"
            )
        )
    });
    let workspace_surface = paths.iter().any(|path| {
        path.contains("/workspace/")
            || path.starts_with("workspace/")
            || path.ends_with("workspace.toml")
            || is_manifest_path(path)
    });
    let global_config_surface = paths.iter().any(|path| {
        matches!(
            Path::new(path).file_name().and_then(|name| name.to_str()),
            Some(".env" | ".envrc" | "Makefile" | "Dockerfile" | "build.gradle" | "pom.xml")
        ) || path.starts_with(".github/")
            || path.starts_with(".aethyme/")
            || path.contains("/config/")
    });
    GraphImpactRiskHints {
        security_surface,
        runtime_surface,
        workspace_surface,
        global_config_surface,
    }
}
