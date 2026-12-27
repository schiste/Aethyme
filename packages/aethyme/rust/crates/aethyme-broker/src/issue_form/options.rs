//! Labels and required flags of form options.

use super::*;

impl IssueFormOption {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Label(label) | Self::Detailed { label, .. } => label,
        }
    }

    pub(super) fn required(&self) -> bool {
        matches!(self, Self::Detailed { required: true, .. })
    }
}
