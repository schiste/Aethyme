//! Names of levels, statuses and groups.

use super::*;

impl BoundaryLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Off => "off",
        }
    }
}

impl BoundaryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Crossed => "crossed",
            Self::Unknown => "unknown",
        }
    }
}

impl BoundaryFinding {
    pub(super) fn groups_label(&self) -> String {
        if self.groups_touched.is_empty() {
            "no group".to_string()
        } else {
            self.groups_touched.join(", ")
        }
    }
}
