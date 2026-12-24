//! The default classification policy.

use super::*;

pub(super) fn default_contract_doc() -> String {
    crate::contract_check::DEFAULT_CONSUMERS_DOC.to_string()
}

pub(super) fn default_pr_size() -> SizeBounds {
    DEFAULT_PR_SIZE
}

pub(super) fn default_pr_size_level() -> PrSizeLevel {
    PrSizeLevel::Warning
}

impl Default for ChangeClassificationPolicy {
    fn default() -> Self {
        Self {
            schema_version: CHANGE_CLASSIFICATION_SCHEMA_VERSION,
            sensitive_paths: Vec::new(),
            migration_paths: default_migrations(),
            exclude_paths: Vec::new(),
            exclude_lockfiles: true,
            trivial: DEFAULT_TRIVIAL,
            contract_doc: default_contract_doc(),
            contract_doc_configured: false,
            pr_size: DEFAULT_PR_SIZE,
            pr_size_configured: false,
            pr_size_level: PrSizeLevel::Warning,
            boundaries: None,
        }
    }
}
