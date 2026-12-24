//! How transcripts and linkage issues are shown.

use super::*;

impl TranscriptView {
    pub(super) fn of(transcript: &Transcript) -> Self {
        Self {
            provider: transcript.provider,
            path: transcript.path.clone(),
            destination: transcript.destination.clone(),
            agent_session_id: transcript.agent_session_id.clone(),
            bytes: transcript.bytes,
        }
    }
}

impl LinkageIssues {
    pub fn any(&self) -> bool {
        self.unreadable_databases > 0
            || self.registry_incomplete
            || self.index_unreadable
            || self.live_holders_incomplete
    }

    /// The kinds of issue present, for advice and status.
    pub fn kinds(&self) -> Vec<String> {
        let mut kinds = Vec::new();
        if self.unreadable_databases > 0 {
            kinds.push(format!(
                "{} unreadable broker database(s)",
                self.unreadable_databases
            ));
        }
        if self.registry_incomplete {
            kinds.push("incomplete worktree registry".to_string());
        }
        if self.index_unreadable {
            kinds.push("unreadable transcript index".to_string());
        }
        if self.live_holders_incomplete {
            kinds.push("live session holders not fully listed".to_string());
        }
        kinds
    }
}
