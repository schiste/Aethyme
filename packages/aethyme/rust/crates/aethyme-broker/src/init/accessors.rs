//! Reading back certification reports and repository identity.

use super::*;

impl InitReport {
    pub fn certified(&self) -> bool {
        self.checks.iter().all(|c| c.status != CheckStatus::Fail)
    }
}

impl CertificationRepository {
    pub fn checkout_root(&self) -> &Path {
        &self.checkout_root
    }

    pub fn main_root(&self) -> &Path {
        &self.main_root
    }

    pub fn source_head(&self) -> Option<&str> {
        self.source_head.as_deref()
    }
}
