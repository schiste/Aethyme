//! Deleting managed copy directories.

use super::*;

/// Remove only empty generation/import directories present in the immutable
/// typed inventory. An untracked entry, changed type, symlink, or inspection/
/// sync error records an unclassified residual and prevents a completion
/// claim.
pub(super) fn delete_managed_copy_directories(
    store: &mut CollaborationStore,
    incident_id: &str,
    inventory: &[FileItem],
) -> Result<bool, SensitiveError> {
    let mut complete = true;
    for root in ["generations", "import-rehearsals"] {
        let prefix = format!("{root}/");
        let items = inventory
            .iter()
            .filter(|item| item.relative_path.starts_with(&prefix))
            .collect::<Vec<_>>();
        if items.is_empty() {
            let root_path = store.project_dir().join(root);
            match fs::symlink_metadata(&root_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    add_residual(
                        store,
                        incident_id,
                        "unclassified_managed_path",
                        root,
                        "unclassified",
                    )?;
                    complete = false;
                }
            }
            continue;
        }

        let mut known = BTreeMap::<String, &FileItem>::new();
        let mut directories = BTreeSet::new();
        let mut states = BTreeMap::<String, String>::new();
        let mut blocked_path = None;
        for item in &items {
            if !item.relative_path.starts_with(&prefix)
                || known.insert(item.relative_path.clone(), item).is_some()
            {
                blocked_path = Some(item.relative_path.clone());
                break;
            }
            let is_directory = is_directory_item(&item.relative_path);
            if is_directory {
                if item.bytes != 0
                    || item.sha256 != managed_copy_directory_digest(&item.relative_path)
                {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
                directories.insert(item.relative_path.clone());
            }
            let state: Option<String> = store
                .read_connection()
                .query_row(
                    "SELECT state FROM local_sensitive_items
                     WHERE incident_id=?1 AND relative_path=?2",
                    rusqlite::params![incident_id, item.relative_path],
                    |row| row.get(0),
                )
                .optional()?;
            match (is_directory, state.as_deref()) {
                (true, Some("pending")) => {
                    states.insert(item.relative_path.clone(), "pending".into());
                }
                (true, Some("deleted")) => {
                    states.insert(item.relative_path.clone(), "deleted".into());
                }
                (false, Some("deleted")) => {
                    states.insert(item.relative_path.clone(), "deleted".into());
                }
                (_, None) => {
                    add_residual(
                        store,
                        incident_id,
                        "unclassified_managed_path",
                        &item.relative_path,
                        "unclassified",
                    )?;
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
                _ => {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
            }
        }
        if blocked_path.is_none() && !directories.contains(&format!("{root}/")) {
            blocked_path = Some(format!("{root}/"));
        }

        // Every inventoried path must have its inventoried parent directory.
        if blocked_path.is_none() {
            for item in &items {
                if item.relative_path == format!("{root}/") {
                    continue;
                }
                let Some(parent) = Path::new(&item.relative_path).parent() else {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                };
                let Some(parent) = directory_item_path(parent) else {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                };
                if !directories.contains(&parent) {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
            }
        }

        // Files must already have a durable deletion state and must be absent.
        if blocked_path.is_none() {
            for item in &items {
                if is_directory_item(&item.relative_path) {
                    continue;
                }
                let path = match safe_managed_path(store.project_dir(), &item.relative_path) {
                    Ok(path) => path,
                    Err(_) => {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    }
                };
                match fs::symlink_metadata(&path) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    _ => {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    }
                }
            }
        }

        // Preflight every inventoried directory before unlinking any. Every
        // present child must have an exact file or directory inventory row.
        if blocked_path.is_none() {
            for item in &items {
                if !is_directory_item(&item.relative_path) {
                    continue;
                }
                let path = match safe_managed_path(store.project_dir(), &item.relative_path) {
                    Ok(path) => path,
                    Err(_) => {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    }
                };
                let metadata = match fs::symlink_metadata(&path) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    }
                    Ok(metadata) => metadata,
                };
                if !metadata.file_type().is_dir() {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
                if states
                    .get(&item.relative_path)
                    .is_some_and(|state| state == "deleted")
                {
                    blocked_path = Some(item.relative_path.clone());
                    break;
                }
                let entries = match fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(_) => {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    }
                };
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(_) => {
                            blocked_path = Some(item.relative_path.clone());
                            break;
                        }
                    };
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    };
                    let child_path = path.join(&name);
                    let child_metadata = match fs::symlink_metadata(&child_path) {
                        Ok(metadata) => metadata,
                        Err(_) => {
                            blocked_path = Some(item.relative_path.clone());
                            break;
                        }
                    };
                    let child_relative = if child_metadata.file_type().is_dir() {
                        format!("{}{name}/", item.relative_path)
                    } else if child_metadata.file_type().is_file() {
                        format!("{}{name}", item.relative_path)
                    } else {
                        blocked_path = Some(item.relative_path.clone());
                        break;
                    };
                    if !known.contains_key(&child_relative) {
                        blocked_path = Some(child_relative);
                        break;
                    }
                }
                if blocked_path.is_some() {
                    break;
                }
            }
        }

        if let Some(relative) = blocked_path {
            add_residual(
                store,
                incident_id,
                "unclassified_managed_path",
                &relative,
                "unclassified",
            )?;
            complete = false;
            continue;
        }

        let mut ordered = directories.into_iter().collect::<Vec<_>>();
        ordered.sort_by(|left, right| {
            Path::new(right)
                .components()
                .count()
                .cmp(&Path::new(left).components().count())
                .then_with(|| right.cmp(left))
        });
        for relative in ordered {
            let Some(item) = known.get(&relative).copied() else {
                complete = false;
                break;
            };
            let path = match safe_managed_path(store.project_dir(), &relative) {
                Ok(path) => path,
                Err(_) => {
                    add_residual(
                        store,
                        incident_id,
                        "unclassified_managed_path",
                        &relative,
                        "unclassified",
                    )?;
                    complete = false;
                    break;
                }
            };
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    set_inventory_item_deleted(store, incident_id, item)?;
                }
                Err(_) => {
                    add_residual(
                        store,
                        incident_id,
                        "unclassified_managed_path",
                        &relative,
                        "unclassified",
                    )?;
                    complete = false;
                    break;
                }
                Ok(metadata) if metadata.file_type().is_dir() => {
                    let mut entries = match fs::read_dir(&path) {
                        Ok(entries) => entries,
                        Err(_) => {
                            add_residual(
                                store,
                                incident_id,
                                "unclassified_managed_path",
                                &relative,
                                "unclassified",
                            )?;
                            complete = false;
                            break;
                        }
                    };
                    match entries.next() {
                        None => {}
                        Some(Ok(entry)) => {
                            let child = entry.file_name().to_string_lossy().into_owned();
                            add_residual(
                                store,
                                incident_id,
                                "unclassified_managed_path",
                                &format!("{}{child}", relative),
                                "unclassified",
                            )?;
                            complete = false;
                            break;
                        }
                        Some(Err(_)) => {
                            add_residual(
                                store,
                                incident_id,
                                "unclassified_managed_path",
                                &relative,
                                "unclassified",
                            )?;
                            complete = false;
                            break;
                        }
                    }
                    if fs::remove_dir(&path).is_err() {
                        add_residual(
                            store,
                            incident_id,
                            "unclassified_managed_path",
                            &relative,
                            "unclassified",
                        )?;
                        complete = false;
                        break;
                    }
                    let Some(parent) = path.parent() else {
                        add_residual(
                            store,
                            incident_id,
                            "unclassified_managed_path",
                            &relative,
                            "unclassified",
                        )?;
                        complete = false;
                        break;
                    };
                    if sync_directory(parent).is_err() {
                        add_residual(
                            store,
                            incident_id,
                            "unclassified_managed_path",
                            &relative,
                            "unclassified",
                        )?;
                        complete = false;
                        break;
                    }
                    set_inventory_item_deleted(store, incident_id, item)?;
                }
                Ok(_) => {
                    add_residual(
                        store,
                        incident_id,
                        "unclassified_managed_path",
                        &relative,
                        "unclassified",
                    )?;
                    complete = false;
                    break;
                }
            }
        }
    }
    Ok(complete)
}
