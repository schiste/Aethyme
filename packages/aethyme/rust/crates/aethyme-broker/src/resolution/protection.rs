//! The paths no resolver may write.

use super::*;

/// The paths no resolver may write.
#[derive(Debug, Clone)]
pub(super) struct Protection {
    /// Requirement harness paths, folded; everything under them too.
    pub(super) harness: BTreeSet<String>,
    /// Files a gate command names, folded.
    pub(super) gate_files: BTreeSet<String>,
    /// The security review rule's globs, as written.
    pub(super) security_patterns: Vec<String>,
    pub(super) security: Option<GlobSet>,
}

pub(super) fn security_patterns_from_config(config: &str) -> Result<Vec<String>, ResolutionError> {
    let value: toml::Value = config
        .parse()
        .map_err(|error| invalid(format!("baseline .aethyme/config is invalid: {error}")))?;
    if let Some(review) = value.get("review") {
        let review = review
            .as_table()
            .ok_or_else(|| invalid("baseline .aethyme/config review section must be a table"))?;
        if let Some(trigger) = review.get("trigger") {
            let trigger = trigger.as_table().ok_or_else(|| {
                invalid("baseline .aethyme/config review.trigger section must be a table")
            })?;
            if trigger.get("rule").is_some_and(|rules| !rules.is_array()) {
                return Err(invalid(
                    "baseline .aethyme/config review.trigger.rule must be an array",
                ));
            }
        }
    }
    let policy =
        crate::review_trigger::ReviewTriggerPolicy::from_toml_str(config, ".aethyme/config")
            .map_err(|error| {
                invalid(format!(
                    "baseline .aethyme/config review policy is invalid: {error}"
                ))
            })?;
    Ok(policy
        .rule
        .into_iter()
        .filter(|rule| {
            rule.require
                .iter()
                .any(|require| require == SECURITY_REQUIREMENT)
        })
        .flat_map(|rule| rule.paths)
        .collect())
}

impl Protection {
    /// The fixed rules, the requirements' harness paths, and the policy the
    /// baseline itself carries: the files its gate commands name and the
    /// paths its security review rule lists.
    pub(super) fn of(
        store: &CollaborationStore,
        baseline: &Entries,
        requirements: &[RequirementRef],
    ) -> Result<Self, ResolutionError> {
        let harness = requirements
            .iter()
            .filter_map(|r| r.path.as_deref())
            .map(fold_path)
            .collect();
        let read = |path: &str| -> Result<Option<String>, ResolutionError> {
            match baseline.get(path.as_bytes()) {
                Some((kind, digest)) => {
                    validate_baseline_config_kind(path, *kind)?;
                    let bytes = composer::blob(store, digest)?;
                    Ok(Some(decode_baseline_config(path, bytes)?))
                }
                None => Ok(None),
            }
        };
        let mut gate_files = BTreeSet::new();
        let config_toml = |stem: &str| baseline_config_toml(stem, |relpath| read(relpath));
        if let Some(gates) = config_toml("gates")? {
            let gates = parse_baseline_gates(&gates)?;
            for gate in gates {
                for token in gate.command.split(|c: char| {
                    c.is_whitespace() || matches!(c, '\'' | '"' | '=' | ';' | '&' | '|' | '(' | ')')
                }) {
                    if let Ok(path) = normalize_path(token)
                        && baseline.contains_key(path.as_bytes())
                    {
                        gate_files.insert(fold_path(&path));
                    }
                }
            }
        }
        let mut security_patterns = match config_toml("config")? {
            Some(config) => security_patterns_from_config(&config)?,
            None => Vec::new(),
        };
        security_patterns.sort();
        security_patterns.dedup();
        let security = if security_patterns.is_empty() {
            None
        } else {
            let mut builder = GlobSetBuilder::new();
            for pattern in &security_patterns {
                let glob = GlobBuilder::new(&fold_path(pattern))
                    .literal_separator(true)
                    .case_insensitive(true)
                    .build()
                    .map_err(|error| invalid(format!("security path {pattern:?}: {error}")))?;
                builder.add(glob);
            }
            Some(
                builder
                    .build()
                    .map_err(|error| invalid(format!("security paths: {error}")))?,
            )
        };
        Ok(Self {
            harness,
            gate_files,
            security_patterns,
            security,
        })
    }

    /// Why `path` is protected, if it is.
    pub(super) fn reason(&self, path: &str) -> Option<String> {
        let folded = fold_path(path);
        let components: Vec<&str> = folded.split('/').collect();
        if let Some(directory) = components[..components.len().saturating_sub(1)]
            .iter()
            .find(|c| PROTECTED_DIRECTORIES.contains(c))
        {
            return Some(format!("{path} is under protected {directory}/"));
        }
        if let Some(name) = components.last()
            && (PROTECTED_FILES.contains(name) || PROTECTED_DIRECTORIES.contains(name))
        {
            return Some(format!("{path} is a protected {name}"));
        }
        if let Some(harness) = self
            .harness
            .iter()
            .find(|h| folded == **h || folded.starts_with(&format!("{h}/")))
        {
            return Some(format!("{path} is requirement harness ({harness})"));
        }
        if self.gate_files.contains(&folded) {
            return Some(format!("{path} is named by a gate command"));
        }
        if self
            .security
            .as_ref()
            .is_some_and(|set| set.is_match(&folded))
        {
            return Some(format!("{path} is on the security review list"));
        }
        None
    }

    pub(super) fn describe(&self) -> Vec<String> {
        let mut rules: Vec<String> = PROTECTED_DIRECTORIES
            .iter()
            .map(|d| format!("dir:{d}"))
            .chain(PROTECTED_FILES.iter().map(|f| format!("file:{f}")))
            .chain(self.harness.iter().map(|h| format!("harness:{h}")))
            .chain(self.gate_files.iter().map(|g| format!("gate:{g}")))
            .chain(
                self.security_patterns
                    .iter()
                    .map(|s| format!("security:{s}")),
            )
            .collect();
        rules.sort();
        rules
    }
}
