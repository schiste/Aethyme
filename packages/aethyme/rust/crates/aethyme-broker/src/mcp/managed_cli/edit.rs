use super::*;

pub(super) fn servers_mut(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    document
        .entry("servers")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "`servers` in the host file is not an array of [[servers]] tables".into())
}

pub(super) fn string_array(items: &[String]) -> Item {
    let mut array = Array::new();
    for item in items {
        array.push(item.as_str());
    }
    value(array)
}

/// Read, edit and validate the host file, then replace it atomically.
pub(super) fn edit_host_file(
    host: &Path,
    name: &str,
    edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let path = host_file(host);
    let (text, mode) = match std::fs::read_to_string(&path) {
        Ok(text) => {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .map(|metadata| metadata.permissions().mode() & 0o7777)
                .unwrap_or(0o600);
            (text, mode)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (format!("schema = {}\n", config::SCHEMA), 0o600)
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| {
        let line = error
            .span()
            .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
        format!(
            "{} is not valid TOML{}; fix it first",
            path.display(),
            line.map(|line| format!(" (line {line})"))
                .unwrap_or_default()
        )
    })?;
    edit(&mut document)?;
    let new_text = document.to_string();
    let (_, errors) = config::parse_and_validate(
        &new_text,
        &path,
        Scope::Host,
        None,
        &super::super::checkouts::GitCheckouts,
    );
    if let Some(error) = errors
        .iter()
        .find(|error| error.entry.as_deref().is_none_or(|entry| entry == name))
    {
        return Err(format!(
            "the edit would be refused, so nothing was written: {error}"
        ));
    }
    write_atomically(host, &path, new_text.as_bytes(), mode)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

pub(super) fn write_atomically(
    host: &Path,
    path: &Path,
    bytes: &[u8],
    mode: u32,
) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(host)?;
    let mut temporary = tempfile::NamedTempFile::new_in(host)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    std::fs::set_permissions(temporary.path(), std::fs::Permissions::from_mode(mode))?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}
