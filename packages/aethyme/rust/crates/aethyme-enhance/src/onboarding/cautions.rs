//! Paths an agent should treat carefully.

use super::*;

const CAUTION_ZONE_NAMES: [&str; 11] = [
    "vendor",
    "third_party",
    "generated",
    "dist",
    "build",
    "coverage",
    "target",
    "node_modules",
    "migrations",
    "fixtures",
    "snapshots",
];

pub(in crate::onboarding) fn collect_caution_zones(
    surface_files: &OnboardingFileSnapshot,
) -> Vec<Value> {
    let mut caution = Vec::new();
    for name in surface_files.top_level_directories() {
        if CAUTION_ZONE_NAMES.contains(&name.as_str()) {
            caution.push(obj(vec![
                ("path", Value::str(name)),
                (
                    "reason",
                    Value::str("likely generated, vendored, fixture, or migration-heavy area"),
                ),
            ]));
        }
    }
    caution
}

pub(in crate::onboarding) fn collect_path_controls(
    surface_files: &OnboardingFileSnapshot,
) -> (Vec<Value>, Vec<Value>) {
    let generated_names = [
        "generated",
        "vendor",
        "third_party",
        "dist",
        "build",
        "coverage",
        "target",
        "node_modules",
    ];
    let dangerous_names = [
        "migrations",
        "terraform",
        "deploy",
        "deployments",
        "k8s",
        "helm",
    ];
    // This output root is part of Aethyme's declared contract rather than an
    // observed input. Keeping it unconditional prevents generation from
    // changing its own next result after the artifacts are committed.
    let mut generated = BTreeSet::from([".aethyme/generated".to_string()]);
    let mut dangerous = BTreeSet::new();
    for path in surface_files.sorted_paths() {
        let components = path.split('/').collect::<Vec<_>>();
        for (index, component) in components.iter().enumerate() {
            if generated_names.contains(component) {
                generated.insert(components[..=index].join("/"));
            }
            if dangerous_names.contains(component) {
                dangerous.insert(components[..=index].join("/"));
            }
        }
    }
    if surface_files.contains_directory(".github/workflows") {
        dangerous.insert(".github/workflows".into());
    }
    for gates in aethyme_config::candidate_relpaths("gates") {
        if surface_files.contains_file(&gates) {
            dangerous.insert(gates);
        }
    }
    (
        generated
            .into_iter()
            .map(|path| {
                obj(vec![
                    ("path", Value::str(path)),
                    (
                        "reason",
                        Value::str("tracked generated or vendored surface; verify ownership before editing"),
                    ),
                    ("provenance", Value::str("tracked path classification")),
                ])
            })
            .collect(),
        dangerous
            .into_iter()
            .map(|path| {
                let reason = if aethyme_config::is_config_twin(&path, "gates") {
                    "repository validation policy; changes affect every broker submission"
                } else if path == ".github/workflows" {
                    "repository automation; changes can affect publication or shared CI"
                } else {
                    "deployment, infrastructure, or migration surface; review repository policy before editing"
                };
                obj(vec![
                    ("path", Value::str(path)),
                    ("reason", Value::str(reason)),
                    ("provenance", Value::str("tracked path classification")),
                ])
            })
            .collect(),
    )
}
