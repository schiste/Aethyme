//! Values a policy has when unset.

use super::*;

pub(super) fn default_schema_version() -> u32 {
    CHANGE_CLASSIFICATION_SCHEMA_VERSION
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn default_migrations() -> Vec<String> {
    DEFAULT_MIGRATIONS.iter().map(|s| s.to_string()).collect()
}

pub(super) fn default_trivial() -> SizeBounds {
    DEFAULT_TRIVIAL
}
