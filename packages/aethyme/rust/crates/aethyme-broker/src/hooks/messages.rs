//! What a `core.hooksPath` finding says.

use super::*;

impl HooksPathProblem {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Missing => "does not exist",
            Self::NotADirectory => "is not a directory",
            Self::NoExecutableHooks => "holds no executable git hook",
        }
    }
}

impl HooksPathFinding {
    /// One-line summary for human output.
    pub fn message(&self) -> String {
        format!(
            "core.hooksPath = {:?} ({} config, {}) {}; git silently skips every hook",
            self.configured,
            self.scope,
            self.origin,
            self.problem.describe()
        )
    }
}
