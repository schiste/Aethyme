//! Classifying a file's units.

use super::*;

pub(in crate::coverage) fn unit_status(status: CoverageFileStatus) -> Option<UnitCoverageStatus> {
    match status {
        CoverageFileStatus::Parsed => Some(UnitCoverageStatus::Parsed),
        CoverageFileStatus::Partial => Some(UnitCoverageStatus::Partial),
        CoverageFileStatus::Unsupported => Some(UnitCoverageStatus::Unsupported),
        CoverageFileStatus::NonCode => None,
    }
}

pub(in crate::coverage) fn is_code_unit_kind(kind: NodeKind) -> bool {
    matches!(
        kind.category(),
        NodeKindCategory::Callable
            | NodeKindCategory::TypeDefining
            | NodeKindCategory::SubSymbol
            | NodeKindCategory::SurfaceFlowNode
    )
}
