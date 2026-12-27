//! What an archive guard lets its cleanup do.

use super::*;

impl<'a> CleanupArchiveGuard<'a> {
    pub(super) fn plan(self) -> &'a crate::CleanupResolvePlan {
        match self {
            Self::LegacySpawned { plan, .. } | Self::Retirement { plan, .. } => plan,
        }
    }

    pub(super) fn archive_path(self) -> &'a Path {
        match self {
            Self::LegacySpawned { archive_path, .. } | Self::Retirement { archive_path, .. } => {
                archive_path
            }
        }
    }

    pub(super) fn permits_adopted(self) -> bool {
        matches!(
            self,
            Self::Retirement {
                allow_adopted: true,
                ..
            }
        )
    }

    pub(super) fn is_retirement(self) -> bool {
        matches!(self, Self::Retirement { .. })
    }
}
