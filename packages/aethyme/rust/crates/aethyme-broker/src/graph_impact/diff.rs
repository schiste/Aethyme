//! Reading a unified diff and digesting it.

use super::*;

/// Parse the deliberately small diff input accepted by the impact contract.
/// JSON is preferred for callers that already have structured paths; the
/// line-oriented form keeps `git diff --name-only` and `--name-status` useful
/// without making the broker parse a patch.
pub fn parse_diff_text(input: &str) -> Result<Vec<String>, GraphImpactContractError> {
    let trimmed = input.trim();
    if looks_like_patch(trimmed) {
        let patch = parse_patch(input)?;
        return Ok(patch
            .files
            .into_iter()
            .map(|file| file.path)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect());
    }
    let raw_paths = if trimmed.starts_with('[') || trimmed.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|_| GraphImpactContractError::InvalidDiffShape)?;
        match value {
            serde_json::Value::Array(entries) => entries,
            serde_json::Value::Object(mut object) => {
                let Some(entries) = object
                    .remove("changed_files")
                    .or_else(|| object.remove("files"))
                else {
                    return Err(GraphImpactContractError::InvalidDiffShape);
                };
                match entries {
                    serde_json::Value::Array(entries) => entries,
                    _ => return Err(GraphImpactContractError::InvalidDiffShape),
                }
            }
            _ => return Err(GraphImpactContractError::InvalidDiffShape),
        }
        .into_iter()
        .map(|entry| match entry {
            serde_json::Value::String(path) => Ok(path),
            _ => Err(GraphImpactContractError::InvalidDiffEntry),
        })
        .collect::<Result<Vec<_>, _>>()?
    } else {
        trimmed
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    return None;
                }
                let path = line
                    .rsplit_once('\t')
                    .map(|(_, path)| path)
                    .or_else(|| {
                        let mut fields = line.splitn(2, char::is_whitespace);
                        let first = fields.next()?;
                        let Some(remainder) = fields.next().map(str::trim) else {
                            return Some(line);
                        };
                        if first.len() <= 2
                            && first.chars().all(|character| {
                                matches!(character, 'A' | 'C' | 'D' | 'M' | 'R' | 'T' | 'U' | 'X')
                            })
                        {
                            Some(remainder)
                        } else {
                            Some(line)
                        }
                    })
                    .map(str::trim)
                    .filter(|path| !path.is_empty())?;
                Some(Ok(path.to_string()))
            })
            .collect::<Result<Vec<_>, GraphImpactContractError>>()?
    };

    let mut paths = BTreeSet::new();
    for path in raw_paths {
        if !is_safe_repo_relative(&path) {
            return Err(GraphImpactContractError::UnsafePath { path });
        }
        paths.insert(path);
    }
    Ok(paths.into_iter().collect())
}

/// Build a deterministic, path-only digest for the evaluated diff.
pub fn diff_digest(changed_files: &[String]) -> String {
    let mut paths = changed_files.to_vec();
    paths.sort();
    paths.dedup();
    digest_json(&paths)
}
