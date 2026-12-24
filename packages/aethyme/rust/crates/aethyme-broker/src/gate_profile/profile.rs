//! Fixtures and digest of an execution profile.

use super::*;

impl ExecutionProfile {
    /// Fixed complete evidence for tests of consumers, not tool observation.
    #[cfg(test)]
    pub(crate) fn fixture_complete() -> Self {
        Self {
            digest: Some(digest(&ProfileFingerprint {
                schema_version: 1,
                os: "fixture",
                architecture: "fixture",
                environment: BTreeMap::new(),
                tools: BTreeMap::new(),
            })),
            writers_quiescent: true,
            incomplete: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_incomplete_quiescent() -> Self {
        Self {
            digest: None,
            writers_quiescent: true,
            incomplete: vec!["fixture: incomplete".to_string()],
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_uncertain() -> Self {
        Self {
            digest: None,
            writers_quiescent: false,
            incomplete: vec!["fixture: uncertain".to_string()],
        }
    }

    /// Why the profile is incomplete, naming each probe. Empty when complete.
    pub(crate) fn incomplete(&self) -> String {
        self.incomplete.join("; ")
    }
}
