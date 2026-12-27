//! What a resolver may write.

use super::*;

impl ResolutionRequest {
    pub fn requirements(&self) -> &[RequirementRef] {
        &self.requirements
    }

    /// The paths a resolver may write: those the members' changes touch.
    pub fn scope(&self) -> &[String] {
        &self.scope
    }

    /// A description of every protected path rule.
    pub fn protected(&self) -> Vec<String> {
        self.protection.describe()
    }
}
