//! Reading the boundary policy.

use super::*;

impl BoundaryPolicy {
    /// Parse and validate the table out of its TOML value.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let raw: RawBoundaries = value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.message().to_string())?;
        if raw.groups.is_empty() {
            return Err("`groups` must name at least one group".into());
        }
        for (name, patterns) in &raw.groups {
            let valid = name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && name.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')
                });
            if !valid {
                return Err(format!(
                    "group name {name:?} must be lowercase letters, digits, `-` and `_`"
                ));
            }
            if patterns.is_empty() {
                return Err(format!("group {name:?} has no globs"));
            }
            for pattern in patterns {
                validate_glob(pattern).map_err(|why| format!("group {name:?}: {why}"))?;
            }
        }
        for pattern in &raw.shared {
            validate_glob(pattern).map_err(|why| format!("`shared`: {why}"))?;
        }
        for set in &raw.allow {
            let distinct: BTreeSet<&String> = set.iter().collect();
            if distinct.len() < 2 || distinct.len() != set.len() {
                return Err(format!(
                    "`allow` entry {set:?} must list at least two distinct groups; one group \
                     per pull request is already the default"
                ));
            }
            for name in set {
                if !raw.groups.contains_key(name) {
                    return Err(format!(
                        "`allow` names {name:?}, which is not a group in `groups`"
                    ));
                }
            }
        }
        for label in &raw.exempt_labels {
            if label.trim().is_empty() || label.contains(['\n', ',']) {
                return Err(format!("exempt label {label:?} is not a usable label name"));
            }
        }
        let mut forbid_imports: Vec<[String; 2]> = Vec::new();
        for pair in &raw.forbid_imports {
            let [from, to] = pair.as_slice() else {
                return Err(format!(
                    "`forbid_imports` entry {pair:?} must be exactly two groups, [from, to]"
                ));
            };
            if from == to {
                return Err(format!(
                    "`forbid_imports` entry [{from:?}, {to:?}] names one group twice; imports \
                     within a group cannot be forbidden"
                ));
            }
            for name in [from, to] {
                if !raw.groups.contains_key(name) {
                    return Err(format!(
                        "`forbid_imports` names {name:?}, which is not a group in `groups`"
                    ));
                }
            }
            let entry = [from.clone(), to.clone()];
            if forbid_imports.contains(&entry) {
                return Err(format!(
                    "`forbid_imports` lists [{from:?}, {to:?}] more than once"
                ));
            }
            forbid_imports.push(entry);
        }
        Ok(Self {
            level: raw.level,
            groups: raw.groups,
            shared: raw.shared,
            allow: raw.allow,
            exempt_labels: raw.exempt_labels,
            forbid_imports,
        })
    }
}

/// Reject a glob the matcher would silently never match.
///
/// `path_matches` understands `**`, a whole-segment `*` and literal segments.
/// `*.rs`, `a**`, `[ab]`, `{a,b}`, `?` and a trailing `/` all read as literals
/// there, so a repository that wrote one would have a group that matches
/// nothing and a boundary that never fires.
pub fn validate_glob(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() {
        return Err("a glob is empty".into());
    }
    if pattern.starts_with('/') {
        return Err(format!(
            "glob {pattern:?} must be relative to the repository root, without a leading `/`"
        ));
    }
    if pattern.ends_with('/') {
        return Err(format!(
            "glob {pattern:?} ends with `/`; write `{pattern}**` to match everything below it"
        ));
    }
    for segment in pattern.split('/') {
        if segment.is_empty() {
            return Err(format!("glob {pattern:?} has an empty path segment"));
        }
        if matches!(segment, "." | "..") {
            return Err(format!("glob {pattern:?} has a `{segment}` segment"));
        }
        if matches!(segment, "*" | "**") {
            continue;
        }
        if segment.contains(['*', '?', '[', ']', '{', '}', '\\']) {
            return Err(format!(
                "glob {pattern:?}: `{segment}` mixes a wildcard with other characters. Only a \
                 whole `*` segment, a whole `**` segment and literal segments are supported"
            ));
        }
    }
    Ok(())
}
