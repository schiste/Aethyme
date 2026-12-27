use super::*;

/// Read both files. With `only`, validate just the entries of that name:
/// `connect` should not pay for (or be blocked by) the others.
pub fn load(sources: &Sources, checkouts: &dyn Checkouts, only: Option<&str>) -> Loaded {
    let mut loaded = Loaded::default();
    let mut host_names: Vec<String> = Vec::new();
    if let Some(path) = &sources.host_file
        && let Some(text) = read_file(&mut loaded, Scope::Host, path)
    {
        host_names = declared_names(&text);
        let (entries, errors) =
            parse_and_validate_only(&text, path, Scope::Host, None, checkouts, only);
        loaded.entries.extend(entries);
        loaded.errors.extend(errors);
    }
    if let Some((checkout, anchor)) = &sources.repository {
        let path = checkout.join(REPOSITORY_FILE);
        if let Some(text) = read_file(&mut loaded, Scope::Repository, &path) {
            let sha256 = super::super::trust::file_digest(text.as_bytes());
            let trusted = sources.trusted_digests.contains(&sha256);
            loaded.repository_trust = Some(RepositoryTrust {
                path: path.clone(),
                identity: anchor.identity.clone(),
                sha256,
                trusted,
            });
            let (entries, errors) = parse_and_validate_only(
                &text,
                &path,
                Scope::Repository,
                Some(anchor),
                checkouts,
                only,
            );
            for mut entry in entries {
                if host_names.contains(&entry.name) {
                    loaded.shadowed.push(entry.name);
                    continue;
                }
                entry.trusted = trusted;
                loaded.entries.push(entry);
            }
            loaded.errors.extend(errors.into_iter().filter(|error| {
                error
                    .entry
                    .as_ref()
                    .is_none_or(|name| !host_names.contains(name))
            }));
            // A shadowed name is reported even when only another entry was validated.
            for name in declared_names(&text) {
                if host_names.contains(&name)
                    && only.is_none_or(|only| only == name)
                    && !loaded.shadowed.contains(&name)
                {
                    loaded.shadowed.push(name);
                }
            }
        }
    }
    loaded
}

pub(super) fn read_file(loaded: &mut Loaded, scope: Scope, path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            loaded.files.push(FileStatus {
                scope,
                path: path.to_path_buf(),
                present: true,
            });
            Some(text)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            loaded.files.push(FileStatus {
                scope,
                path: path.to_path_buf(),
                present: false,
            });
            None
        }
        Err(error) => {
            loaded.files.push(FileStatus {
                scope,
                path: path.to_path_buf(),
                present: true,
            });
            loaded
                .errors
                .push(file_error(path, "unreadable", error.to_string()));
            None
        }
    }
}

/// Every entry name a file declares, valid or not.
pub(super) fn declared_names(text: &str) -> Vec<String> {
    toml::from_str::<toml::Table>(text)
        .ok()
        .and_then(|table| {
            table
                .get("servers")
                .and_then(toml::Value::as_array)
                .cloned()
        })
        .map(|servers| {
            servers
                .iter()
                .filter_map(|server| server.get("name").and_then(toml::Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn file_error(path: &Path, code: &'static str, message: String) -> ConfigError {
    ConfigError {
        file: path.to_path_buf(),
        entry: None,
        field: None,
        code,
        message,
    }
}
