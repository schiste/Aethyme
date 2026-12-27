//! Source paths, areas and finding order.

use super::*;

pub(super) fn is_source_path(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    matches!(
        extension,
        Some(
            "rs" | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "go"
                | "java"
                | "kt"
                | "kts"
                | "swift"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "rb"
                | "php"
                | "vue"
                | "svelte"
        )
    )
}

pub(super) fn source_area(path: &str) -> String {
    let parts = path.split('/').collect::<Vec<_>>();
    if parts.len() <= 1 {
        return ".".into();
    }
    if matches!(
        parts[0],
        "src" | "lib" | "app" | "apps" | "packages" | "crates" | "services"
    ) && parts.len() > 2
    {
        format!("{}/{}", parts[0], parts[1])
    } else {
        parts[0].into()
    }
}

pub(crate) fn sort_findings(findings: &mut [GateDiagnostic]) {
    findings.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then(left.gate.cmp(&right.gate))
            .then(left.summary.cmp(&right.summary))
    });
}
