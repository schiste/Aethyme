//! Renaming the tab of a session through the Chau7 bridge.

use super::*;

pub(crate) fn rename_session_tab(
    session: &Session,
    previous_short_name: Option<&str>,
    repository_name_fallback: Option<&str>,
) -> SessionTabRename {
    let Some(identity) = SessionTabIdentity::from_session(session, repository_name_fallback) else {
        return SessionTabRename::Pending {
            reason: "session has no short name".into(),
        };
    };

    let mut command = bridge_command();
    let mut api = match McpStdioClient::connect(&mut command) {
        Ok(api) => api,
        Err(error) => {
            return SessionTabRename::Pending {
                reason: format!("Chau7 MCP is unavailable: {error}"),
            };
        }
    };
    rename_session_tab_with_api(&identity, previous_short_name, &mut api)
}

fn bridge_command() -> Command {
    if let Some(path) = env::var_os("AETHYME_CHAU7_MCP_BRIDGE") {
        return Command::new(path);
    }

    if let Some(home) = env::var_os("HOME") {
        let path = PathBuf::from(home).join(".chau7/bin/chau7-mcp-bridge");
        if path.is_file() {
            return Command::new(path);
        }
    }

    Command::new("chau7-mcp-bridge")
}

pub(super) trait Chau7Api {
    fn tabs(&mut self) -> Result<Vec<Chau7Tab>, String>;
    fn rename_tab(&mut self, tab_id: &str, title: &str) -> Result<(), String>;
}

pub(super) fn rename_session_tab_with_api(
    session: &SessionTabIdentity<'_>,
    previous_short_name: Option<&str>,
    api: &mut impl Chau7Api,
) -> SessionTabRename {
    let tabs = match api.tabs() {
        Ok(tabs) => tabs,
        Err(error) => {
            return SessionTabRename::Pending {
                reason: format!("could not list Chau7 tabs: {error}"),
            };
        }
    };

    let tab_id = match resolve_target_tab_id(session, previous_short_name, &tabs) {
        Ok(tab_id) => tab_id,
        Err(TabResolution::Pending(reason)) => return SessionTabRename::Pending { reason },
        Err(TabResolution::Refused(reason)) => return SessionTabRename::Refused { reason },
    };
    let title = session.title();

    if tabs
        .iter()
        .any(|tab| tab.tab_id == tab_id && tab.tab_name.as_deref() == Some(title.as_str()))
    {
        return SessionTabRename::Renamed { tab_id, title };
    }

    match api.rename_tab(&tab_id, &title) {
        Ok(()) => SessionTabRename::Renamed { tab_id, title },
        Err(error) => SessionTabRename::Pending {
            reason: format!("Chau7 refused or could not apply the title: {error}"),
        },
    }
}
