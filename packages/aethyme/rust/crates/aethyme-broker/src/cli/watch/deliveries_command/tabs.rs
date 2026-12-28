//! The tab snapshot, and the session context a matched tab records.

use super::*;

/// The Chau7 `tab_list` array, from `--tabs-file` or standard input.
pub(super) fn read_tab_snapshot(
    tabs_file: Option<&std::path::Path>,
) -> Result<Vec<crate::Chau7Tab>, UsageError> {
    let raw = match tabs_file {
        Some(path) => std::fs::read_to_string(path).map_err(|error| {
            UsageError::Message(format!("cannot read {}: {error}", path.display()))
        })?,
        None => {
            use std::io::Read;
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|error| {
                    UsageError::Message(format!("cannot read tabs from stdin: {error}"))
                })?;
            buffer
        }
    };
    let tabs: Vec<crate::Chau7Tab> = serde_json::from_str(&raw).map_err(|error| {
        UsageError::Message(format!(
            "tab snapshot is not a Chau7 tab_list array: {error}"
        ))
    })?;
    Ok(tabs)
}

pub(super) fn record_tab_context(
    broker: &mut crate::Broker,
    session_id: i64,
    tabs: &[crate::Chau7Tab],
    tab_id: Option<&str>,
) -> Result<(), UsageError> {
    if let Some(tab) = tab_id.and_then(|tab_id| tabs.iter().find(|tab| tab.tab_id == tab_id)) {
        broker
            .store()
            .update_session_context(session_id, &tab.session_context())?;
    }
    Ok(())
}
