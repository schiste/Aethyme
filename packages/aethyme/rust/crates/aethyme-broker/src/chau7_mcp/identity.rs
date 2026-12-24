//! The tab title a broker session is given.

use super::*;

impl<'a> SessionTabIdentity<'a> {
    pub(super) fn from_session(
        session: &'a Session,
        repository_name_fallback: Option<&'a str>,
    ) -> Option<Self> {
        Some(Self {
            id: session.id,
            worktree_path: &session.worktree_path,
            branch: &session.branch,
            repository_name: session
                .repository_name
                .as_deref()
                .or(repository_name_fallback),
            tab_name: session.tab_name.as_deref(),
            short_name: session.short_name.as_deref()?,
        })
    }

    pub(super) fn title(&self) -> String {
        session_tab_title(self.id, self.short_name)
    }
}

pub(super) fn session_tab_title(session_id: i64, short_name: &str) -> String {
    format!("{session_id} - {short_name}")
}
