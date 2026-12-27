//! Blast radius and activation.

use super::*;

pub(super) fn scope_kind(kind: &ScopeKind) -> &'static str {
    match kind {
        ScopeKind::File => "file",
        ScopeKind::Folder => "folder",
        ScopeKind::Symbol => "symbol",
        ScopeKind::Area => "area",
    }
}

pub(super) fn symbol_kind(kind: &SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Class => "class",
        SymbolKind::Constant => "constant",
    }
}

pub(super) fn task_kind(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::ExplainRepo => "explain_repo",
        TaskKind::ExplainComponent => "explain_component",
        TaskKind::ChangeSymbol => "change_symbol",
        TaskKind::TraceImpact => "trace_impact",
        TaskKind::NavigateConfigOwnership => "navigate_config_ownership",
        TaskKind::Unknown => "unknown",
    }
}
