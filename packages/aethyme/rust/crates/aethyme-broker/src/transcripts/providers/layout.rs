//! Where each provider keeps its transcripts.

use super::*;

impl Layout {
    pub fn codex_sessions(&self) -> Option<PathBuf> {
        self.codex_home.as_ref().map(|home| home.join("sessions"))
    }

    pub fn codex_archived(&self) -> Option<PathBuf> {
        self.codex_home
            .as_ref()
            .map(|home| home.join("archived_sessions"))
    }

    pub fn claude_projects(&self) -> Option<PathBuf> {
        self.claude_home.as_ref().map(|home| home.join("projects"))
    }

    /// Where archived Claude transcripts live: Aethyme's own host state.
    pub fn claude_archive(&self) -> PathBuf {
        self.host_dir.join("claude")
    }
}
