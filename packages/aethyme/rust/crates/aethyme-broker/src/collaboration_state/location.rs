//! Project keys and the collaboration root.

use super::*;

impl ProjectKey {
    pub fn parse(text: &str) -> Result<Self, CollaborationStateError> {
        let bytes = text.as_bytes();
        let valid = !bytes.is_empty()
            && bytes.len() <= 64
            && bytes[0] != b'-'
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
        if valid {
            Ok(Self(text.to_string()))
        } else {
            Err(CollaborationStateError::InvalidProjectKey {
                key: text.to_string(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl CollaborationRoot {
    /// `<host state>/collaboration`.
    pub fn resolve() -> Result<Self, CollaborationStateError> {
        let (host_state, source) = crate::host_state::resolve_host_state_dir()
            .ok_or(CollaborationStateError::Unavailable)?;
        Ok(Self {
            path: host_state.join(ROOT_DIRECTORY),
            source: RootSource::HostState(source),
        })
    }

    /// The root under an explicitly named host state directory.
    pub fn under_host_state(host_state: &Path) -> Self {
        Self {
            path: host_state.join(ROOT_DIRECTORY),
            source: RootSource::Explicit,
        }
    }
}
