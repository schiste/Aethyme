use super::*;

/// Parse one file and validate each entry. Invalid entries are left out and
/// reported; valid ones are kept, so one bad entry does not disable the rest.
pub fn parse_and_validate(
    text: &str,
    path: &Path,
    scope: Scope,
    anchor: Option<&RepositoryAnchor>,
    checkouts: &dyn Checkouts,
) -> (Vec<Entry>, Vec<ConfigError>) {
    parse_and_validate_only(text, path, scope, anchor, checkouts, None)
}

/// [`parse_and_validate`], validating only entries called `only` when given.
pub fn parse_and_validate_only(
    text: &str,
    path: &Path,
    scope: Scope,
    anchor: Option<&RepositoryAnchor>,
    checkouts: &dyn Checkouts,
    only: Option<&str>,
) -> (Vec<Entry>, Vec<ConfigError>) {
    let file: ServicesFile = match toml::from_str(text) {
        Ok(file) => file,
        Err(error) => {
            let line = error
                .span()
                .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
            let message = match line {
                Some(line) => format!("line {line}: {}", error.message()),
                None => error.message().to_string(),
            };
            return (Vec::new(), vec![file_error(path, "invalid_toml", message)]);
        }
    };
    if file.schema != SCHEMA {
        return (
            Vec::new(),
            vec![file_error(
                path,
                "unsupported_schema",
                format!(
                    "schema {} is not supported; this build reads schema {SCHEMA}",
                    file.schema
                ),
            )],
        );
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    for raw in file.servers {
        if seen.contains(&raw.name) {
            if only.is_none_or(|only| only == raw.name) {
                errors.push(ConfigError {
                    file: path.to_path_buf(),
                    entry: Some(raw.name.clone()),
                    field: Some("name"),
                    code: "duplicate_name",
                    message: "another entry in this file has the same name".into(),
                });
            }
            continue;
        }
        seen.push(raw.name.clone());
        if only.is_some_and(|only| only != raw.name) {
            continue;
        }
        match validate_entry(raw, path, scope, anchor, checkouts) {
            Ok(entry) => entries.push(entry),
            Err(error) => errors.push(*error),
        }
    }
    (entries, errors)
}
