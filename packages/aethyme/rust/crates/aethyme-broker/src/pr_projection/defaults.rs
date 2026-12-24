//! The values a projection policy has when unset.

use super::*;

pub(super) fn default_projection_schema_version() -> u32 {
    PR_PROJECTION_SCHEMA_VERSION
}

pub(super) fn default_true() -> bool {
    true
}

pub(crate) fn default_label_prefix() -> String {
    "aethyme/".to_string()
}

impl Default for PrProjectionPolicy {
    fn default() -> Self {
        Self {
            schema_version: PR_PROJECTION_SCHEMA_VERSION,
            enabled: false,
            comment: true,
            label_prefix: default_label_prefix(),
            label_areas: true,
            label_surfaces: true,
            label_risk: true,
            label_size: true,
            label_reviews: true,
            reserved: BTreeSet::new(),
            protected_labels: BTreeSet::new(),
            create_missing_labels: true,
        }
    }
}
