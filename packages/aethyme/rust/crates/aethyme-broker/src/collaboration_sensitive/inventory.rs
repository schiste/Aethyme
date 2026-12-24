//! Preparing the inventory of an incident.

use super::*;

pub(super) fn prepare_inventory(
    store: &mut CollaborationStore,
    marker: &Marker,
) -> Result<Vec<FileItem>, SensitiveError> {
    let existing: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT inventory_digest FROM local_sensitive_incidents WHERE id=?1",
            [&marker.incident_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if existing.is_some() {
        let mut statement = store.connection().prepare(
            "SELECT relative_path,sha256,bytes FROM local_sensitive_items
             WHERE incident_id=?1 ORDER BY relative_path",
        )?;
        let rows = statement.query_map([&marker.incident_id], |row| {
            Ok(FileItem {
                relative_path: row.get(0)?,
                sha256: row.get(1)?,
                bytes: nonnegative_u64(row, 2, "negative sensitive inventory byte count")?,
            })
        })?;
        return Ok(rows.collect::<Result<Vec<_>, _>>()?);
    }

    let mut files = Vec::new();
    let mut unknown = Vec::new();
    for path in [
        Path::new("objects"),
        Path::new("spool/archive"),
        Path::new("spool/gc"),
    ] {
        collect_tree(store, path, &mut files, &mut unknown)?;
    }
    for path in [Path::new("generations"), Path::new("import-rehearsals")] {
        let root = path.to_string_lossy().into_owned();
        let prefix = format!("{root}/");
        if collect_managed_copy_tree(store, path, &mut files, &mut unknown).is_err() {
            // Keep no partial per-file inventory when a source tree could not
            // be inspected completely. The durable root residual blocks a
            // managed-cleanup completion claim while preserving visibility.
            files.retain(|item| !item.relative_path.starts_with(&prefix));
            unknown.push(prefix);
        }
    }
    if collect_view_tree(store, Path::new("views"), &mut files, &mut unknown).is_err() {
        // Do not create a partial per-file inventory for a view tree that could
        // not be read completely. The durable root residual prevents any later
        // group deletion while still making the refusal visible in status.
        files.retain(|item| !item.relative_path.starts_with("views/"));
        unknown.push("views/".into());
    }
    let capture_control_paths = match capture_lock_control_paths(store.project_dir()) {
        Ok(Some(paths)) => paths,
        Ok(None) => Vec::new(),
        Err(()) => {
            unknown.push("spool/capture".into());
            Vec::new()
        }
    };
    let capture_notice_ingress_lock_control =
        match capture_notice_ingress_lock_control_path(store.project_dir()) {
            Ok(present) => present,
            Err(()) => {
                unknown.push(CAPTURE_NOTICE_INGRESS_LOCK_PATH.into());
                false
            }
        };
    // Lock and verifier-authority state is control state, not archived source.
    // Leave it in place and report the exact roots as unmanaged residuals.
    for name in ["objects", "spool"] {
        let path = store.project_dir().join(name);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            unknown.push(name.to_string());
            continue;
        }
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries.collect::<Result<Vec<_>, _>>()?,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let child = match entry.file_name().into_string() {
                Ok(child) => child,
                Err(_) => {
                    unknown.push(format!("{name}/<non-utf8-name>"));
                    continue;
                }
            };
            let expected = if name == "spool" {
                matches!(
                    child.as_str(),
                    "archive" | "gc" | "gc.lock" | "sensitive-response.lock"
                ) || (child == "capture" && !capture_control_paths.is_empty())
                    || (child == "capture-notice-ingress.lock"
                        && capture_notice_ingress_lock_control)
            } else {
                child == "sha256"
            };
            if !expected {
                unknown.push(format!("{name}/{child}"));
            }
        }
    }
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    unknown.sort();
    unknown.dedup();
    let tables = database_inventory(store)?;
    let exports = external_exports(store, &mut unknown)?;
    let source_repositories = {
        let mut statement = store
            .read_connection()
            .prepare("SELECT DISTINCT repository FROM capture_operations ORDER BY repository")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let digest = inventory_digest(&files, &tables, &exports);
    let project_dir = store.project_dir().to_path_buf();
    let root_entries = fs::read_dir(&project_dir)?.collect::<Result<Vec<_>, _>>()?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    for item in &files {
        tx.execute(
            "INSERT INTO local_sensitive_items
             (incident_id,relative_path,sha256,bytes,state) VALUES (?1,?2,?3,?4,'pending')",
            rusqlite::params![
                marker.incident_id,
                item.relative_path,
                item.sha256,
                item.bytes
            ],
        )?;
    }
    for item in &tables {
        tx.execute(
            "INSERT INTO local_sensitive_table_inventory
             (incident_id,table_name,row_count,bytes,sha256,state)
             VALUES (?1,?2,?3,?4,?5,'pending')",
            rusqlite::params![
                marker.incident_id,
                item.table_name,
                item.row_count,
                item.bytes,
                item.sha256
            ],
        )?;
    }
    for path in &unknown {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence) VALUES (?1,'unclassified_managed_path',?2,'unclassified')",
            rusqlite::params![marker.incident_id, path],
        )?;
    }
    for path in &capture_control_paths {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'capture_operation_lock_control',?2,'unmanaged')",
            rusqlite::params![marker.incident_id, path],
        )?;
    }
    if capture_notice_ingress_lock_control {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'capture_notice_ingress_lock_control',?2,'unmanaged')",
            rusqlite::params![marker.incident_id, CAPTURE_NOTICE_INGRESS_LOCK_PATH],
        )?;
    }
    let view_roots = unknown
        .iter()
        .filter_map(|path| {
            if path == "views" || path == "views/" {
                return Some("views/".to_string());
            }
            let relative = path.strip_prefix("views/")?;
            let view = relative.split('/').next().filter(|view| !view.is_empty())?;
            Some(format!("views/{view}/"))
        })
        .collect::<BTreeSet<_>>();
    for view_root in view_roots {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'analysis_view_layout_unclassified',?2,'unclassified')",
            rusqlite::params![marker.incident_id, view_root],
        )?;
    }
    for source_path in &source_repositories {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'captured_source_repository_copy',?2,'unmanaged')",
            rusqlite::params![marker.incident_id, source_path],
        )?;
    }
    for item in &exports {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_exports
             (path,kind,sha256,bytes,state,created_ms)
             VALUES (?1,?2,?3,?4,?5,?6)",
            rusqlite::params![
                item.path,
                item.kind,
                item.sha256,
                item.bytes,
                item.state,
                now_ms()
            ],
        )?;
        let recorded: (String, String, i64, String) = tx.query_row(
            "SELECT kind,sha256,bytes,state FROM local_sensitive_exports WHERE path=?1",
            [&item.path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        if recorded.0 != item.kind
            || recorded.1 != item.sha256
            || u64::try_from(recorded.2).ok() != Some(item.bytes)
            || recorded.3 != item.state
        {
            return Err(SensitiveError::Mismatch);
        }
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'previous_external_export_copy',?2,'unmanaged')",
            rusqlite::params![marker.incident_id, item.path],
        )?;
    }
    for (code, permanence) in [
        ("unregistered_external_exports", "unmanaged"),
        ("git_worktrees_and_remotes", "unmanaged"),
        ("host_backups_and_filesystem_snapshots", "unmanaged"),
        ("logs_previews_and_process_memory", "unmanaged"),
        ("legacy_binary_readers_and_process_memory", "unmanaged"),
    ] {
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence) VALUES (?1,?2,'',?3)",
            rusqlite::params![marker.incident_id, code, permanence],
        )?;
    }
    for name in ["controller-locks", "agent-locks", "verifier-authority"] {
        let path = project_dir.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            tx.execute(
                "INSERT OR IGNORE INTO local_sensitive_residuals
                 (incident_id,code,relative_path,permanence)
                 VALUES (?1,'preserved_authority_or_lock_state',?2,'unmanaged')",
                rusqlite::params![marker.incident_id, name],
            )?;
        }
    }
    for entry in root_entries {
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(_) => {
                tx.execute(
                    "INSERT OR IGNORE INTO local_sensitive_residuals
                     (incident_id,code,relative_path,permanence)
                     VALUES (?1,'unclassified_managed_path','<non-utf8-name>','unclassified')",
                    [&marker.incident_id],
                )?;
                continue;
            }
        };
        if matches!(
            name.as_str(),
            "objects"
                | "spool"
                | "views"
                | "generations"
                | "import-rehearsals"
                | "controller-locks"
                | "agent-locks"
                | "verifier-authority"
                | "state.db"
                | "state.db-wal"
                | "state.db-shm"
                | crate::collaboration_state::ROOT_MARKER
        ) {
            continue;
        }
        tx.execute(
            "INSERT OR IGNORE INTO local_sensitive_residuals
             (incident_id,code,relative_path,permanence)
             VALUES (?1,'unclassified_managed_path',?2,'unclassified')",
            rusqlite::params![marker.incident_id, name],
        )?;
    }
    tx.execute(
        "UPDATE local_sensitive_incidents SET state='purging',inventory_digest=?2,updated_ms=?3 WHERE id=?1",
        rusqlite::params![marker.incident_id, digest, now_ms()],
    )?;
    tx.commit()?;
    Ok(files)
}

pub(super) fn safe_managed_path(root: &Path, relative: &str) -> Result<PathBuf, SensitiveError> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(SensitiveError::Invalid(
            "inventory path is not relative".into(),
        ));
    }
    let mut current = root.to_path_buf();
    for component in rel.components() {
        current.push(component.as_os_str());
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(current),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() {
            return Err(SensitiveError::Invalid(
                "inventory path traverses a symlink".into(),
            ));
        }
    }
    Ok(current)
}
