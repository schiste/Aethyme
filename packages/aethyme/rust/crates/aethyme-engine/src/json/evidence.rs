//! Blast radius and activation.

use super::*;

pub(super) fn anchor(anchor: &Anchor) -> String {
    let kind = match anchor.kind {
        crate::context_pack::AnchorKind::Symbol => "symbol",
        crate::context_pack::AnchorKind::File => "file",
        crate::context_pack::AnchorKind::Folder => "folder",
    };
    let file = anchor
        .file
        .as_deref()
        .map(string)
        .unwrap_or_else(|| "null".to_string());
    format!(
        "{{\"kind\":{},\"id\":{},\"file\":{},\"reason\":{}}}",
        string(kind),
        string(&anchor.id),
        file,
        string(&anchor.reason)
    )
}

pub(super) fn dependency(edge: &DependencyEdge) -> String {
    format!(
        "{{\"from\":{},\"to\":{},\"kind\":{}}}",
        string(&edge.from),
        string(&edge.to),
        string(&edge.kind)
    )
}

pub(super) fn impact(item: &ImpactItem) -> String {
    format!(
        "{{\"symbol\":{},\"file\":{},\"reason\":{}}}",
        string(&item.symbol),
        string(&item.file),
        string(&item.reason)
    )
}

pub(super) fn snippet(snippet: &Snippet) -> String {
    format!(
        "{{\"file\":{},\"start_line\":{},\"end_line\":{},\"kind\":{}}}",
        string(&snippet.file),
        snippet.start_line,
        snippet.end_line,
        string(&snippet.kind)
    )
}
