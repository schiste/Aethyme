//! Deleting view groups.

use super::*;

pub(super) fn delete_view_group(
    store: &mut CollaborationStore,
    incident_id: &str,
    group: &ViewGroup,
) -> Result<bool, SensitiveError> {
    if has_prior_view_refusal(store, incident_id, &group.relative_root)? {
        return Ok(false);
    }
    let states = view_item_states(store, incident_id, &group.items)?;
    let generations = match validate_view_inventory(group) {
        Ok(generations) => generations,
        Err(()) => {
            return record_view_block(
                store,
                incident_id,
                &group.relative_root,
                ViewBlock::Unclassified,
            );
        }
    };
    let (actual, unknown) = match scan_view_tree(store, group) {
        Ok(found) => found,
        Err(_) => {
            return record_view_block(
                store,
                incident_id,
                &group.relative_root,
                ViewBlock::Unclassified,
            );
        }
    };
    if !actual_view_matches_inventory(group, &states, &actual, &unknown) {
        return record_view_block(
            store,
            incident_id,
            &group.relative_root,
            ViewBlock::Unclassified,
        );
    }
    if group.items.iter().all(|item| {
        states
            .get(&item.relative_path)
            .is_some_and(|state| state == "deleted")
    }) {
        return Ok(true);
    }

    let view_path = store
        .project_dir()
        .join(group.relative_root.trim_end_matches('/'));
    match hold_state(&view_path) {
        Ok(Some(true)) => {
            return record_view_block(store, incident_id, &group.relative_root, ViewBlock::Busy);
        }
        Err(()) => {
            return record_view_block(
                store,
                incident_id,
                &group.relative_root,
                ViewBlock::Unclassified,
            );
        }
        Ok(None | Some(false)) => {}
    }

    let current_item = group
        .items
        .iter()
        .find(|item| item.relative_path == format!("{}CURRENT", group.relative_root))
        .ok_or_else(|| SensitiveError::Invalid("view inventory has no CURRENT row".into()))?;
    let current_present = actual.contains_key(&current_item.relative_path);
    if current_present {
        match strict_current_generation(&store.project_dir().join(&current_item.relative_path)) {
            Ok(current) if generations.contains(&current) => {}
            _ => {
                return record_view_block(
                    store,
                    incident_id,
                    &group.relative_root,
                    ViewBlock::Unclassified,
                );
            }
        }
    }
    let non_pin_files_deleted = group
        .items
        .iter()
        .filter(|item| {
            !is_directory_item(&item.relative_path) && !item.relative_path.ends_with("/.pin")
        })
        .all(|item| {
            states
                .get(&item.relative_path)
                .is_some_and(|state| state == "deleted")
                && !actual.contains_key(&item.relative_path)
        });
    let terminal_metadata_only = !current_present
        && states
            .get(&current_item.relative_path)
            .is_some_and(|state| state == "deleted")
        && non_pin_files_deleted;
    if !current_present && !terminal_metadata_only {
        return record_view_block(
            store,
            incident_id,
            &group.relative_root,
            ViewBlock::Unclassified,
        );
    }

    let mut pins = Vec::new();
    for generation in &generations {
        let pin_path = format!("{}gen-{generation}/.pin", group.relative_root);
        let Some(pin_item) = group
            .items
            .iter()
            .find(|item| item.relative_path == pin_path)
        else {
            return record_view_block(
                store,
                incident_id,
                &group.relative_root,
                ViewBlock::Unclassified,
            );
        };
        match actual.get(&pin_path) {
            Some(_)
                if states
                    .get(&pin_path)
                    .is_some_and(|state| state == "pending") =>
            {
                let path = store.project_dir().join(&pin_path);
                match open_and_lock_view_pin(&path, pin_item) {
                    Ok(file) => pins.push(LockedViewPin {
                        item: pin_item.clone(),
                        _file: file,
                    }),
                    Err(block) => {
                        return record_view_block(store, incident_id, &group.relative_root, block);
                    }
                }
            }
            None if states
                .get(&pin_path)
                .is_some_and(|state| state == "deleted")
                && terminal_metadata_only => {}
            _ => {
                return record_view_block(
                    store,
                    incident_id,
                    &group.relative_root,
                    ViewBlock::Unclassified,
                );
            }
        }
    }

    let deletion = (|| -> Result<(), SensitiveError> {
        // Content files go first, with CURRENT and every pin still in place.
        for item in &group.items {
            if !is_directory_item(&item.relative_path)
                && item
                    .relative_path
                    .starts_with(&format!("{}gen-", group.relative_root))
                && !item.relative_path.ends_with("/.pin")
            {
                delete_view_file(store, incident_id, item)?;
            }
        }
        // Other inventoried metadata files are removed only after generation
        // content, while CURRENT and pins still protect the old view shape.
        for item in &group.items {
            if is_directory_item(&item.relative_path)
                || item.relative_path == current_item.relative_path
                || item.relative_path.ends_with("/.pin")
                || item
                    .relative_path
                    .starts_with(&format!("{}gen-", group.relative_root))
            {
                continue;
            }
            delete_view_file(store, incident_id, item)?;
        }
        if current_present {
            delete_view_file(store, incident_id, current_item)?;
        }
        // All extant pin locks remain held through the last pin unlink.
        for pin in &pins {
            delete_view_file(store, incident_id, &pin.item)?;
        }
        let mut directories = group
            .items
            .iter()
            .filter(|item| is_directory_item(&item.relative_path))
            .collect::<Vec<_>>();
        directories.sort_by_key(|item| std::cmp::Reverse(item.relative_path.matches('/').count()));
        for item in directories {
            delete_view_directory(store, incident_id, item)?;
        }
        Ok(())
    })();
    match deletion {
        Ok(()) => Ok(true),
        Err(SensitiveError::Sqlite(error)) => Err(SensitiveError::Sqlite(error)),
        Err(SensitiveError::State(error)) => Err(SensitiveError::State(error)),
        Err(_) => record_view_block(
            store,
            incident_id,
            &group.relative_root,
            ViewBlock::Unclassified,
        ),
    }
}

pub(super) fn delete_views_root(
    store: &mut CollaborationStore,
    incident_id: &str,
    inventory: &[FileItem],
    states: &BTreeMap<String, String>,
    groups_complete: bool,
) -> Result<bool, SensitiveError> {
    let Some(item) = inventory.iter().find(|item| item.relative_path == "views/") else {
        let child_views = inventory
            .iter()
            .any(|candidate| candidate.relative_path.starts_with("views/"));
        let root = store.project_dir().join("views");
        if child_views || fs::symlink_metadata(root).is_ok() {
            add_residual(
                store,
                incident_id,
                "analysis_view_inventory_incomplete",
                "views/",
                "unclassified",
            )?;
            return Ok(false);
        }
        return Ok(true);
    };
    let child_views = inventory
        .iter()
        .filter(|candidate| {
            candidate.relative_path.starts_with("views/") && candidate.relative_path != "views/"
        })
        .collect::<Vec<_>>();
    if child_views.is_empty() {
        return record_view_block(store, incident_id, "views/", ViewBlock::Unclassified);
    }
    if !groups_complete {
        return Ok(false);
    }
    let Some(state) = states.get("views/") else {
        return Err(SensitiveError::Invalid(
            "views root is absent from the immutable state map".into(),
        ));
    };
    let path = safe_managed_path(store.project_dir(), "views/")?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && state == "deleted" => {
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            record_view_block(store, incident_id, "views/", ViewBlock::Unclassified)
        }
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.file_type().is_dir() && state == "pending" => {
            if fs::read_dir(&path)?.next().transpose()?.is_some() {
                return record_view_block(store, incident_id, "views/", ViewBlock::Unclassified);
            }
            fs::remove_dir(&path)?;
            sync_directory(store.project_dir())?;
            set_inventory_item_deleted(store, incident_id, item)?;
            Ok(true)
        }
        Ok(_) => record_view_block(store, incident_id, "views/", ViewBlock::Unclassified),
    }
}

pub(super) fn delete_inventory_item(
    store: &mut CollaborationStore,
    incident_id: &str,
    item: &FileItem,
) -> Result<bool, SensitiveError> {
    let path = safe_managed_path(store.project_dir(), &item.relative_path)?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(metadata) => {
            if !metadata.file_type().is_file() {
                add_residual(
                    store,
                    incident_id,
                    "managed_path_changed_type",
                    &item.relative_path,
                    "unclassified",
                )?;
                store.connection().execute(
                    "UPDATE local_sensitive_items SET state='residual' WHERE incident_id=?1 AND relative_path=?2",
                    rusqlite::params![incident_id, item.relative_path],
                )?;
                return Ok(false);
            }
            let (digest, bytes) = hash_file(&path)?;
            if digest != item.sha256 || bytes != item.bytes {
                add_residual(
                    store,
                    incident_id,
                    "managed_file_changed_after_inventory",
                    &item.relative_path,
                    "unclassified",
                )?;
                store.connection().execute(
                    "UPDATE local_sensitive_items SET state='residual' WHERE incident_id=?1 AND relative_path=?2",
                    rusqlite::params![incident_id, item.relative_path],
                )?;
                return Ok(false);
            }
            fs::remove_file(&path)?;
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
        }
    }
    store.connection().execute(
        "UPDATE local_sensitive_items SET state='deleted' WHERE incident_id=?1 AND relative_path=?2",
        rusqlite::params![incident_id, item.relative_path],
    )?;
    Ok(true)
}
