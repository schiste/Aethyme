//! Refusing duplicate prerequisite refs.

use super::*;

pub(super) fn refuse_duplicate_recovery_prerequisite_refs(
    root: &Path,
    removed_archive: &Path,
    expected_refs: &[RecoveryArchivePrerequisiteRef],
    deadline: Instant,
) -> Result<(), String> {
    require_real_directory(root)?;
    let expected_names = expected_refs
        .iter()
        .map(|reference| reference.ref_name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let entries = std::fs::read_dir(root)
        .map_err(|error| format!("cannot scan archive siblings before releasing refs: {error}"))?;
    let mut scanned = 0_usize;
    for entry in entries {
        if Instant::now() >= deadline {
            return Err(
                "archive sibling scan exceeded its deadline; prerequisite refs were retained"
                    .into(),
            );
        }
        scanned = scanned.saturating_add(1);
        if scanned > MAX_RECOVERY_ARCHIVE_TREE_ENTRIES {
            return Err(format!(
                "archive sibling scan exceeded its {}-entry bound; prerequisite refs were retained",
                MAX_RECOVERY_ARCHIVE_TREE_ENTRIES
            ));
        }
        let entry = entry.map_err(|error| {
            format!("cannot read archive sibling entry; prerequisite refs were retained: {error}")
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            format!("cannot inspect archive sibling; prerequisite refs were retained: {error}")
        })?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "archive sibling {} is a symlink; prerequisite refs were retained because duplicate use cannot be ruled out",
                path.display()
            ));
        }
        if metadata.is_file() {
            continue;
        }
        if !metadata.is_dir() {
            return Err(format!(
                "archive sibling {} has an unsupported file type; prerequisite refs were retained",
                path.display()
            ));
        }
        if same_path(&path, removed_archive) {
            return Err(
                "archive path reappeared during sibling scan; prerequisite refs were retained"
                    .into(),
            );
        }
        // Staging cut short while its manifest was written: its record, which
        // the manifest takes its refs from and which is complete before
        // anything else, then has to decide.
        let mut record_decides = false;
        for (file_name, max_bytes, schema_version) in [
            (
                MANIFEST_FILE,
                MAX_RECOVERY_MANIFEST_BYTES,
                PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION,
            ),
            (
                RETIREMENT_ARCHIVE_RECORD_FILE,
                MAX_RETIREMENT_ARCHIVE_RECORD_BYTES,
                PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION,
            ),
        ] {
            let file_path = path.join(file_name);
            let bytes = match read_regular_file_no_follow(&file_path, max_bytes) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !record_decides => {
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "cannot safely read archive sibling {} while checking prerequisite refs; refs were retained: {error}",
                        file_path.display()
                    ));
                }
            };
            let value: serde_json::Value = match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_)
                    if file_name == MANIFEST_FILE
                        && path
                            .extension()
                            .is_some_and(|extension| extension == "partial") =>
                {
                    record_decides = true;
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "cannot parse archive sibling {} while checking prerequisite refs; refs were retained: {error}",
                        file_path.display()
                    ));
                }
            };
            if record_decides {
                // The whole record, not only its refs, has to be sound.
                read_retirement_archive_record(&path).map_err(|reason| {
                    format!(
                        "archive sibling {} has no readable manifest or record; prerequisite refs were retained: {reason}",
                        path.display()
                    )
                })?;
            }
            let is_v6 = value
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
                == Some(u64::from(schema_version));
            let Some(refs_value) = value.get("prerequisite_refs") else {
                if is_v6 || record_decides {
                    return Err(format!(
                        "schema v6 sibling {} is missing prerequisite refs; refs were retained",
                        file_path.display()
                    ));
                }
                continue;
            };
            let refs: Vec<RecoveryArchivePrerequisiteRef> = serde_json::from_value(
                refs_value.clone(),
            )
            .map_err(|error| {
                format!(
                    "cannot decode prerequisite refs in sibling {}; refs were retained: {error}",
                    file_path.display()
                )
            })?;
            if is_v6 && refs.is_empty() {
                return Err(format!(
                    "schema v6 sibling {} has an empty prerequisite set; refs were retained",
                    file_path.display()
                ));
            }
            if let Some(reference) = refs
                .iter()
                .find(|reference| expected_names.contains(reference.ref_name.as_str()))
            {
                return Err(format!(
                    "archive sibling {} also references prerequisite {}; refs were retained",
                    path.display(),
                    reference.ref_name
                ));
            }
        }
    }
    Ok(())
}
