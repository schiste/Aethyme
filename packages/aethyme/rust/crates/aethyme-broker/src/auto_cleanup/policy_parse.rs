//! Reading the policy from the configuration file.

use super::*;

impl AutoCleanupPolicy {
    /// `[cleanup]` of one config text (TOML), validated as [`Self::load`]
    /// does; `path` names where the text came from in messages.
    pub(crate) fn from_config_toml(path: &Path, text: &str) -> Result<Self, String> {
        let root: toml::Value = toml::from_str(text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        let Some(table) = root.get("cleanup") else {
            return Ok(Self::default());
        };
        let table = table
            .as_table()
            .ok_or_else(|| "[cleanup] must be a table".to_string())?;
        let mut policy = Self::default();
        for (key, value) in table {
            // One list of keys, shared with `certify`: a key missing from it
            // is refused here before any arm can accept it.
            if !CLEANUP_CONFIG_KEYS.contains(&key.as_str()) {
                return Err(format!("[cleanup] has no key {key:?}"));
            }
            match key.as_str() {
                "auto_remove" => {
                    policy.auto_remove = value
                        .as_bool()
                        .ok_or_else(|| "[cleanup] auto_remove must be true or false".to_string())?;
                }
                "strict" => {
                    policy.strict = value
                        .as_bool()
                        .ok_or_else(|| "[cleanup] strict must be true or false".to_string())?;
                }
                "ignored_directory_sweep" => {
                    policy.ignored_directory_sweep = value.as_bool().ok_or_else(|| {
                        "[cleanup] ignored_directory_sweep must be true or false".to_string()
                    })?;
                }
                "regenerable" | "keep" => {
                    let list = value
                        .as_array()
                        .and_then(|items| {
                            items
                                .iter()
                                .map(|item| item.as_str().map(str::to_string))
                                .collect::<Option<Vec<_>>>()
                        })
                        .ok_or_else(|| format!("[cleanup] {key} must be a list of strings"))?;
                    for glob in &list {
                        if key == "regenerable" {
                            validate_regenerable_glob(glob)?;
                        } else {
                            globset::Glob::new(glob).map_err(|error| {
                                format!("[cleanup] {key} glob {glob:?}: {error}")
                            })?;
                        }
                    }
                    if key == "regenerable" {
                        policy.regenerable = list;
                    } else {
                        policy.keep = list;
                    }
                }
                "unattended_unlinks_per_second" => {} // Parsed by gc::unattended_pacing.
                "delete_merged_session_branches" => {
                    // Read by the merged-branch lane; validated here.
                    value.as_bool().ok_or_else(|| {
                        "[cleanup] delete_merged_session_branches must be true or false".to_string()
                    })?;
                }
                PRUNE_STALE_GIT_LITTER_KEY => {
                    // Read by the ref-backlog lane; validated here.
                    value.as_bool().ok_or_else(|| {
                        format!("[cleanup] {PRUNE_STALE_GIT_LITTER_KEY} must be true or false")
                    })?;
                }
                crate::jj_op_history::KEEP_CONFIG_KEY => {
                    // Read by the JJ operation-history lane; validated here.
                    crate::jj_op_history::parse_keep(Some(value))?;
                }
                crate::jj_orphan_workspaces::CONFIG_KEY => {
                    // Read by the JJ orphan workspace lane; validated here.
                    crate::jj_orphan_workspaces::parse_per_pass(Some(value))?;
                }
                key if key == crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS.key => {
                    // Read by the checkout retirement lane; validated here.
                    crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS.parse(Some(value))?;
                }
                key if key == crate::cleanup_whole_setting::PRUNE_DEAD_REGISTRATIONS.key => {
                    // Read by the dead registration lane; validated here.
                    crate::cleanup_whole_setting::PRUNE_DEAD_REGISTRATIONS.parse(Some(value))?;
                }
                ABANDONED_OPERATION_CONFIG_KEY => {
                    // Read by the checkout retirement lane; validated here.
                    parse_abandoned_operation_after_hours(Some(value))?;
                }
                RECOVERY_ARCHIVE_BOUND_CONFIG_KEY => {
                    // Read by the checkout retirement lane; validated here.
                    parse_recovery_archive_bound_gib(Some(value))?;
                }
                VENV_MARKERS_CONFIG_KEY => {
                    // Read by the strip pass; validated here.
                    parse_venv_markers(Some(value))?;
                }
                IDLE_STRIP_CONFIG_KEY => {
                    // Read by the idle strip pass; validated here.
                    parse_idle_strip_after_hours(Some(value))?;
                }
                // Read by the abandonment window's per-class gate; validated here.
                key if crate::stale_session_policy::is_policy_key(key) => {
                    crate::stale_session_policy::validate_key(key, value)?;
                }
                other => return Err(format!("[cleanup] has no key {other:?}")),
            }
        }
        Ok(policy)
    }

    /// Strict mode (or an unreadable policy) leaves ignored output to an
    /// explicit reviewed cleanup instead of a background artifact sweep.
    pub(crate) fn artifact_sweep_allowed(main_root: &Path) -> bool {
        Self::load(main_root).is_ok_and(|policy| !policy.strict)
    }

    pub(super) fn glob_set(globs: &[String]) -> globset::GlobSet {
        let mut builder = globset::GlobSetBuilder::new();
        for glob in globs {
            if let Ok(glob) = globset::Glob::new(glob) {
                builder.add(glob);
            }
        }
        builder
            .build()
            .unwrap_or_else(|_| globset::GlobSet::empty())
    }

    /// Whether `path` (or its final component) matches a `keep` pin.
    pub fn is_pinned(&self, worktree: &Path) -> bool {
        if self.keep.is_empty() {
            return false;
        }
        let set = Self::glob_set(&self.keep);
        set.is_match(worktree)
            || worktree
                .file_name()
                .is_some_and(|name| set.is_match(Path::new(name)))
    }
}
