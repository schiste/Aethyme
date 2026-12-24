//! Finding the tab a session runs in.

use super::*;

pub(super) enum TabResolution {
    Pending(String),
    Refused(String),
}

pub(super) fn resolve_target_tab_id(
    session: &SessionTabIdentity<'_>,
    previous_short_name: Option<&str>,
    tabs: &[Chau7Tab],
) -> Result<String, TabResolution> {
    let path_match = match resolve_session_tab(tabs, session.worktree_path, session.branch) {
        Ok(resolution) => Some(resolution.tab_id),
        Err(crate::Chau7ResolutionRefusal::NoTabForWorktree { .. }) => None,
        Err(reason) => {
            return Err(TabResolution::Refused(format!(
                "session worktree did not resolve uniquely: {reason:?}"
            )));
        }
    };

    let Some(repository_name) = session.repository_name else {
        return Err(TabResolution::Pending(
            "cannot safely match a Chau7 tab by title without repository identity; supply --repo-name"
                .into(),
        ));
    };
    let mut expected_names = Vec::new();
    if let Some(name) = session.tab_name.filter(|name| !name.trim().is_empty()) {
        expected_names.push(name.to_string());
    }
    if let Some(previous) = previous_short_name {
        expected_names.push(session_tab_title(session.id, previous));
    }

    if let Some(path_match) = path_match {
        let tab = tabs
            .iter()
            .find(|tab| tab.tab_id == path_match)
            .ok_or_else(|| {
                TabResolution::Refused("resolved Chau7 tab disappeared from its snapshot".into())
            })?;
        if !repository_matches(session.repository_name, tab) {
            return Err(TabResolution::Refused(format!(
                "tab {path_match} belongs to a different repository"
            )));
        }
        return Ok(path_match);
    }

    let mut matched_ids = Vec::new();
    for expected_name in expected_names {
        let matches: Vec<&Chau7Tab> = tabs
            .iter()
            .filter(|tab| {
                tab.tab_name.as_deref() == Some(expected_name.as_str())
                    && tab_repository_name(tab).as_deref() == Some(repository_name)
            })
            .collect();
        if matches.len() > 1 {
            return Err(TabResolution::Refused(format!(
                "tab name {expected_name:?} matches multiple Chau7 tabs"
            )));
        }
        if let Some(tab) = matches.first()
            && !matched_ids.iter().any(|id| id == &tab.tab_id)
        {
            matched_ids.push(tab.tab_id.clone());
        }
    }

    match matched_ids.as_slice() {
        [tab_id] => Ok(tab_id.clone()),
        [] => Err(TabResolution::Pending(
            "no Chau7 tab matched the session worktree or its recorded title".into(),
        )),
        _ => Err(TabResolution::Refused(
            "the session worktree and recorded title identify different Chau7 tabs".into(),
        )),
    }
}

fn repository_matches(repository_name: Option<&str>, tab: &Chau7Tab) -> bool {
    repository_name
        .map(|expected| tab_repository_name(tab).as_deref() == Some(expected))
        .unwrap_or(true)
}

fn tab_repository_name(tab: &Chau7Tab) -> Option<String> {
    tab.session_context().repository_name
}
