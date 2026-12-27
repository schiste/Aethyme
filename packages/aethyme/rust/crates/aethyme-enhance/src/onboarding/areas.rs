//! The repository's areas and their roles.

use super::*;

const AREA_ROLE_MAP: &[(&str, &str)] = &[
    ("src", "source"),
    ("lib", "source"),
    ("app", "application"),
    ("apps", "application"),
    ("packages", "workspace"),
    ("services", "workspace"),
    ("backend", "service"),
    ("frontend", "service"),
    ("cmd", "entrypoints"),
    ("internal", "internal"),
    ("includes", "source"),
    ("tests", "tests"),
    ("test", "tests"),
    ("__tests__", "tests"),
    ("spec", "tests"),
    ("specs", "tests"),
    ("docs", "docs"),
    ("doc", "docs"),
    ("scripts", "tooling"),
    ("tools", "tooling"),
    ("tooling", "tooling"),
    ("bin", "tooling"),
    (".github", "automation"),
    ("infra", "infrastructure"),
    ("deploy", "infrastructure"),
    ("deployments", "infrastructure"),
    ("docker", "infrastructure"),
    ("terraform", "infrastructure"),
    ("k8s", "infrastructure"),
    ("helm", "infrastructure"),
    ("public", "assets"),
    ("static", "assets"),
    ("assets", "assets"),
    ("vendor", "generated_or_vendor"),
    ("third_party", "generated_or_vendor"),
    ("generated", "generated_or_vendor"),
    ("dist", "generated_or_vendor"),
    ("build", "generated_or_vendor"),
    ("coverage", "generated_or_vendor"),
    ("target", "generated_or_vendor"),
    ("node_modules", "generated_or_vendor"),
];

fn area_role_reason(role: &str) -> &'static str {
    match role {
        "source" => "conventional source directory",
        "application" => "top-level application area",
        "workspace" => "workspace-style package container",
        "service" => "service or deployable area",
        "tests" => "conventional test directory",
        "docs" => "documentation area",
        "tooling" => "developer tooling or scripts",
        "automation" => "automation and CI configuration",
        "infrastructure" => "deployment or infrastructure configuration",
        "assets" => "public assets or static files",
        "generated_or_vendor" => "generated output or vendored dependencies",
        "entrypoints" => "binary or service entrypoint area",
        "internal" => "internal implementation area",
        _ => unreachable!("all mapped roles covered"),
    }
}

pub(in crate::onboarding) fn collect_areas(surface_files: &OnboardingFileSnapshot) -> Vec<Value> {
    let mut areas = Vec::new();
    for name in surface_files.top_level_directories() {
        let Some((_, role)) = AREA_ROLE_MAP.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        areas.push(obj(vec![
            ("path", Value::str(name.clone())),
            ("role", Value::str(*role)),
            ("reason", Value::str(area_role_reason(role))),
            ("confidence", Value::str("high")),
        ]));
    }
    areas
}
