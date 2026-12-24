//! Derived edges and test recognition.

use super::*;

pub(crate) fn is_code_symbol(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Function
            | NodeKind::Method
            | NodeKind::Class
            | NodeKind::Enum
            | NodeKind::Interface
            | NodeKind::Struct
            | NodeKind::Trait
            | NodeKind::TypeAlias
            | NodeKind::GlobalVariable
            | NodeKind::BehaviorTestSurface
            | NodeKind::CliSurface
            | NodeKind::CredentialOperation
            | NodeKind::JobSurface
            | NodeKind::MiddlewareInstallation
            | NodeKind::ProxySurface
            | NodeKind::QueueSurface
            | NodeKind::RouteSurface
            | NodeKind::WebhookSurface
            | NodeKind::WorkerSurface
    )
}

pub(in crate::relationships) fn derived_edge(
    source: NodeId,
    target: NodeId,
    attributes: EdgeAttributes,
) -> Edge {
    Edge::new(
        source,
        target,
        attributes,
        Source::Derived,
        Confidence::from_milli(850).expect("850 is within confidence range"),
    )
}

pub(in crate::relationships) fn is_test_file(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts.last().copied().unwrap_or_default();
    parts.contains(&"tests")
        || name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.ends_with(".test.ts")
        || name.ends_with(".test.tsx")
        || name.ends_with(".spec.ts")
        || name.ends_with(".spec.tsx")
}

pub(in crate::relationships) fn is_test_function(name: &str) -> bool {
    name.starts_with("test_") || name.ends_with("_test")
}
