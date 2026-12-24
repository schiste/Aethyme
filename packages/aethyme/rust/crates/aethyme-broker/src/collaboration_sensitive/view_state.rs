//! The state of view items and refusals.

use super::*;

pub(super) fn view_item_states(
    store: &CollaborationStore,
    incident_id: &str,
    items: &[FileItem],
) -> Result<BTreeMap<String, String>, SensitiveError> {
    let mut states = BTreeMap::new();
    let mut statement = store
        .read_connection()
        .prepare("SELECT relative_path,state FROM local_sensitive_items WHERE incident_id=?1")?;
    let rows = statement.query_map([incident_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (path, state) = row?;
        if items.iter().any(|item| item.relative_path == path) {
            states.insert(path, state);
        }
    }
    if items
        .iter()
        .any(|item| !states.contains_key(&item.relative_path))
    {
        return Err(SensitiveError::Invalid(
            "view item is absent from the immutable inventory state".into(),
        ));
    }
    Ok(states)
}

pub(super) fn has_prior_view_refusal(
    store: &CollaborationStore,
    incident_id: &str,
    relative_root: &str,
) -> Result<bool, SensitiveError> {
    Ok(store.read_connection().query_row(
        "SELECT EXISTS(
             SELECT 1 FROM local_sensitive_residuals
             WHERE incident_id=?1 AND permanence='unclassified'
               AND (relative_path=?2 OR substr(relative_path,1,length(?2))=?2)
         )",
        rusqlite::params![incident_id, relative_root],
        |row| row.get(0),
    )?)
}

pub(super) fn record_view_block(
    store: &mut CollaborationStore,
    incident_id: &str,
    relative_root: &str,
    block: ViewBlock,
) -> Result<bool, SensitiveError> {
    match block {
        ViewBlock::Busy => add_residual(
            store,
            incident_id,
            "analysis_view_reader_or_hold_active",
            relative_root,
            "transient",
        )?,
        ViewBlock::Unclassified => add_residual(
            store,
            incident_id,
            "analysis_view_layout_unclassified",
            relative_root,
            "unclassified",
        )?,
    }
    Ok(false)
}
