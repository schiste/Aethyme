//! Which edges count as imports, and names.

use super::*;

/// Whether an edge of this kind is an import for `forbid_imports`.
pub(super) fn counts_as_import(kind: EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::Import
            | EdgeKind::TypeImport
            | EdgeKind::Dynamic
            | EdgeKind::Reexport
            | EdgeKind::PyLocal
    )
}

pub(super) fn kind_name(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Import => "import",
        EdgeKind::TypeImport => "type_import",
        EdgeKind::Dynamic => "dynamic",
        EdgeKind::Reexport => "reexport",
        EdgeKind::PyLocal => "python_local",
        EdgeKind::Mock => "mock",
        EdgeKind::DocLink => "doc_link",
        EdgeKind::DataRef => "data_ref",
    }
}

impl ImportCheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Violations => "violations",
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
        }
    }
}
