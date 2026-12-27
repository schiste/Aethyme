//! Inspect marker and temporary names.

use super::*;

pub(in super::super) fn marker_temporary_names(
    path: &Path,
    directory: &File,
    expected_directory: DirectoryIdentity,
) -> Result<Vec<String>, BrokerError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(path).map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| BrokerError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let bytes = entry.file_name();
        let raw = bytes.as_bytes();
        if !raw.starts_with(TEMP_PREFIX.as_bytes()) {
            continue;
        }
        let suffix = &raw[TEMP_PREFIX.len()..];
        if suffix.len() != 32 + TEMP_SUFFIX.len()
            || !suffix[..32]
                .iter()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
            || &suffix[32..] != TEMP_SUFFIX.as_bytes()
        {
            return Err(refusal(
                "repository UUID marker has an unrecognized temporary-file prefix",
            ));
        }
        let name = std::str::from_utf8(raw)
            .map_err(|_| refusal("repository UUID temporary name is not UTF-8"))?
            .to_owned();
        names.push(name);
    }
    verify_directory_name(path, expected_directory)?;
    let _ = directory;
    names.sort();
    Ok(names)
}

pub(in super::super) fn inspect_marker_inventory(
    path: &Path,
    directory: &File,
    expected_directory: DirectoryIdentity,
) -> Result<MarkerInventory, BrokerError> {
    let temporary_names = marker_temporary_names(path, directory, expected_directory)?;
    if temporary_names.len() > 1 {
        return Err(refusal(
            "multiple repository UUID marker recovery entries are present",
        ));
    }
    let target = open_marker_file(
        directory,
        MARKER_NAME,
        if temporary_names.is_empty() { 1 } else { 2 },
    )?
    .map(|(uuid, identity)| MarkerFile {
        name: MARKER_NAME.to_owned(),
        identity,
        uuid,
    });
    let mut temporaries = Vec::new();
    for name in temporary_names {
        if let Some((uuid, identity)) =
            open_marker_file(directory, &name, if target.is_some() { 2 } else { 1 })?
        {
            temporaries.push(MarkerFile {
                name,
                identity,
                uuid,
            });
        } else {
            return Err(refusal("repository UUID marker temporary disappeared"));
        }
    }
    verify_directory_name(path, expected_directory)?;
    Ok(MarkerInventory {
        target,
        temporaries,
    })
}
