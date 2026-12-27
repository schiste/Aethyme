//! What a SQLite sidecar must look like.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SidecarMetadataViolation {
    NotRegularFile,
    WrongOwner,
    ZeroLinks,
    MultipleLinks,
    GroupWritable,
    WorldWritable,
    IdentityChanged,
}

impl SidecarMetadataViolation {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::NotRegularFile => "not a regular file",
            Self::WrongOwner => "not owned by the effective user",
            Self::ZeroLinks => "has zero links",
            Self::MultipleLinks => "has multiple links",
            Self::GroupWritable => "is group-writable",
            Self::WorldWritable => "is world-writable",
            Self::IdentityChanged => "identity changed from the lstat snapshot",
        }
    }
}

/// How long one sidecar's name may keep moving before it is refused. A
/// time limit, not a pass count: on Linux an unlink shows zero links until
/// the unlinking process finishes it, and that process can be descheduled
/// for longer than many passes take (64 passes ran out on CI).
pub(super) const SIDECAR_SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) const SIDECAR_RECHECK_PAUSE: std::time::Duration = std::time::Duration::from_millis(1);

#[derive(Clone, Copy)]
pub(super) enum SidecarCheckStage {
    Lstat,
    Opened,
    Named,
}

pub(super) fn sidecar_metadata_violation(
    metadata: &impl GuardMetadata,
) -> Option<SidecarMetadataViolation> {
    if !metadata.is_regular_file() {
        return Some(SidecarMetadataViolation::NotRegularFile);
    }
    if metadata.owner_uid() != effective_uid() {
        return Some(SidecarMetadataViolation::WrongOwner);
    }
    match metadata.link_count() {
        0 => return Some(SidecarMetadataViolation::ZeroLinks),
        1 => {}
        _ => return Some(SidecarMetadataViolation::MultipleLinks),
    }
    if metadata.permission_mode() & 0o020 != 0 {
        return Some(SidecarMetadataViolation::GroupWritable);
    }
    if metadata.permission_mode() & 0o002 != 0 {
        return Some(SidecarMetadataViolation::WorldWritable);
    }
    None
}

pub(super) fn sidecar_snapshot_violation(
    metadata: &impl GuardMetadata,
    expected: FileIdentity,
) -> Option<SidecarMetadataViolation> {
    sidecar_metadata_violation(metadata).or_else(|| {
        (file_identity(metadata) != expected).then_some(SidecarMetadataViolation::IdentityChanged)
    })
}

pub(super) fn sidecar_check_refusal(
    stage: SidecarCheckStage,
    path: &Path,
    violation: SidecarMetadataViolation,
) -> BrokerError {
    let prefix = match stage {
        SidecarCheckStage::Lstat => {
            "SQLite sidecar is not an owned, non-group/world-writable regular file with one link"
        }
        SidecarCheckStage::Opened => "SQLite sidecar changed while opening",
        SidecarCheckStage::Named => "SQLite sidecar name changed while opening",
    };
    refusal(format!(
        "{prefix}: {} (reason: {})",
        path.display(),
        violation.description()
    ))
}
