//! Loading and saving the journal of written issues.

use super::*;

impl Journal {
    pub(super) fn load(run_dir: &Path) -> Result<Self, OutcomeIssueError> {
        let path = run_dir.join(STATE_FILE);
        let state = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| OutcomeIssueError::Io {
                action: "parse",
                path: path.clone(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => State {
                schema: STATE_SCHEMA,
                ..State::default()
            },
            Err(source) => {
                return Err(OutcomeIssueError::Io {
                    action: "read",
                    path,
                    source,
                });
            }
        };
        Ok(Self { path, state })
    }

    pub(super) fn save(&self) -> Result<(), OutcomeIssueError> {
        let bytes =
            serde_json::to_vec_pretty(&self.state).map_err(|error| OutcomeIssueError::Io {
                action: "serialize",
                path: self.path.clone(),
                source: std::io::Error::other(error),
            })?;
        crate::atomic_file::with_synced_temporary(&self.path, &bytes, |temporary| {
            std::fs::rename(temporary, &self.path)
        })
        .map_err(|source| OutcomeIssueError::Io {
            action: "write",
            path: self.path.clone(),
            source,
        })
    }

    pub(super) fn entry(&mut self, request: &OutcomeIssueRequest) -> &mut FingerprintState {
        let key = format!("{}#{}", request.repository, request.fingerprint);
        self.state
            .fingerprints
            .entry(key)
            .or_insert_with(|| FingerprintState {
                repository: request.repository.clone(),
                ..FingerprintState::default()
            })
    }
}
