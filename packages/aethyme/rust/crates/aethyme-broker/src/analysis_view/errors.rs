//! Error codes and build options.

use super::*;

impl ViewError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound { .. } => "not_found",
            Self::Retired { .. } => "retired",
            Self::OverlaysUnsupported => "overlays_unsupported",
            Self::IncompatibleProfile { .. } => "incompatible_analysis_profile",
            Self::Held { .. } => "held",
            Self::Pinned { .. } => "pinned",
            Self::InvalidHolder => "invalid_holder",
            Self::Source { .. } => "source_unavailable",
            Self::Sensitive(crate::collaboration_sensitive::SensitiveError::Quarantined) => {
                "quarantined"
            }
            Self::Sensitive(_) => "sensitive_response",
            Self::Index(_) => "index_failed",
            Self::Corrupt { .. } => "corrupt_view",
            Self::Io { .. } => "io",
            #[cfg(test)]
            Self::Injected(_) => "injected",
        }
    }
}

pub(super) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ViewError + '_ {
    move |source| ViewError::Io {
        path: path.to_path_buf(),
        source,
    }
}

impl ViewOptions {
    pub fn new(profile: ViewProfile) -> Self {
        Self {
            profile,
            #[cfg(test)]
            fault: None,
        }
    }

    #[cfg(test)]
    pub(super) fn check(&self, at: Fault) -> Result<(), ViewError> {
        if self.fault == Some(at) {
            return Err(ViewError::Injected(at));
        }
        Ok(())
    }
}
