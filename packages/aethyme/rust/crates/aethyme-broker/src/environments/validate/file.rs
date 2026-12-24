//! Validating a whole environments file.

use super::{
    Collector, Diagnostic, valid_name, valid_route_domain, validate_budget_outcomes,
    validate_budgets, validate_keep_awake, validate_pools, validate_prebuild, validate_profile,
};
use crate::environments::spec::{ENVIRONMENTS_SCHEMA, EnvironmentsFile, HostEnvironmentsFile};
use globset::Glob;
use std::collections::BTreeSet;

pub fn validate(
    file: &EnvironmentsFile,
    host: &HostEnvironmentsFile,
    file_label: &str,
    host_label: &str,
) -> Vec<Diagnostic> {
    let mut c = Collector {
        file: file_label,
        out: Vec::new(),
    };
    if file.schema != ENVIRONMENTS_SCHEMA {
        c.push(
            "unsupported_schema",
            None,
            None,
            Some("schema"),
            format!("schema {} is not supported by this binary", file.schema),
            format!("set schema = {ENVIRONMENTS_SCHEMA}, or upgrade aethyme"),
        );
        return c.out;
    }
    if file.ports.start == 0 || file.ports.start > file.ports.end {
        c.push(
            "invalid_port_range",
            None,
            None,
            Some("ports"),
            "ports needs a non-zero inclusive start..end range",
            "e.g. [ports] start = 42000, end = 42999",
        );
    }
    if !valid_route_domain(&file.route_domain) {
        c.push(
            "invalid_route_domain",
            None,
            None,
            Some("route_domain"),
            format!("{:?} is not a hostname", file.route_domain),
            "use lowercase DNS labels separated by dots, e.g. \"localhost\"",
        );
    }
    if file.default_idle_seconds < 60 {
        c.push(
            "idle_too_short",
            None,
            None,
            Some("default_idle_seconds"),
            "idle thresholds under 60 seconds park environments mid-use",
            "set default_idle_seconds >= 60",
        );
    }

    validate_pools(&mut c, file, host, host_label);
    validate_budgets(&mut c, file);
    validate_budget_outcomes(&mut c, file);
    validate_prebuild(&mut c, file);
    validate_keep_awake(&mut c, file);

    let mut names = BTreeSet::new();
    for profile in &file.profiles {
        let name = profile.name.as_str();
        if !valid_name(name) {
            c.push(
                "invalid_name",
                Some(name),
                None,
                Some("name"),
                "profile names must match [a-z][a-z0-9_-]{0,31}",
                "rename the profile",
            );
        }
        if !names.insert(name) {
            c.push(
                "duplicate_profile",
                Some(name),
                None,
                Some("name"),
                "profile declared more than once",
                "give each profile a unique name",
            );
        }
        validate_profile(&mut c, file, host, profile);
    }
    if file.profiles.is_empty() {
        c.push(
            "no_profiles",
            None,
            None,
            Some("profiles"),
            "no profiles are declared",
            "add at least one [[profiles]] table",
        );
    }
    if let Some(default) = &file.default_profile
        && !names.contains(default.as_str())
    {
        c.push(
            "unknown_profile",
            None,
            None,
            Some("default_profile"),
            format!("default_profile {default:?} is not a declared profile"),
            "name a declared profile",
        );
    }

    let mut rule_names = BTreeSet::new();
    for rule in &file.rules {
        let field = format!("rules.{}", rule.name);
        if !valid_name(&rule.name) || !rule_names.insert(rule.name.as_str()) {
            c.push(
                "invalid_rule_name",
                None,
                None,
                Some(&field),
                "rule names must be unique and match [a-z][a-z0-9_-]{0,31}",
                "rename the rule",
            );
        }
        if !names.contains(rule.min_profile.as_str()) {
            c.push(
                "unknown_profile",
                None,
                None,
                Some(&format!("{field}.min_profile")),
                format!(
                    "min_profile {:?} is not a declared profile",
                    rule.min_profile
                ),
                "name a declared profile",
            );
        }
        if rule.paths.is_empty() {
            c.push(
                "empty_rule",
                None,
                None,
                Some(&format!("{field}.paths")),
                "a rule without paths never fires",
                "add at least one glob",
            );
        }
        for (list, patterns) in [("paths", &rule.paths), ("exclude", &rule.exclude)] {
            for pattern in patterns {
                if let Err(error) = Glob::new(pattern) {
                    c.push(
                        "invalid_glob",
                        None,
                        None,
                        Some(&format!("{field}.{list}")),
                        format!("{pattern:?}: {error}"),
                        "fix the glob syntax",
                    );
                }
            }
        }
    }

    let mut shared_names = BTreeSet::new();
    for shared in &file.shared {
        let field = format!("shared.{}", shared.name);
        if !valid_name(&shared.name) || !shared_names.insert(shared.name.as_str()) {
            c.push(
                "invalid_shared_name",
                None,
                None,
                Some(&field),
                "shared environment names must be unique and match [a-z][a-z0-9_-]{0,31}",
                "rename the shared environment",
            );
        }
        match file.profiles.iter().find(|p| p.name == shared.profile) {
            None => c.push(
                "unknown_profile",
                None,
                None,
                Some(&format!("{field}.profile")),
                format!("profile {:?} is not declared", shared.profile),
                "name a declared profile",
            ),
            Some(profile) if !profile.uses_shared.is_empty() => c.push(
                "shared_uses_shared",
                Some(&profile.name),
                None,
                Some("uses_shared"),
                "a profile used as a shared environment cannot itself use shared environments",
                "remove uses_shared from this profile or use another profile",
            ),
            Some(_) => {}
        }
        if shared.reference.trim().is_empty() {
            c.push(
                "invalid_ref",
                None,
                None,
                Some(&format!("{field}.ref")),
                "ref must not be empty",
                "use \"default_branch\", \"integration\" or refs/heads/<name>",
            );
        }
        if shared.redeploy_on == super::super::spec::RedeployOn::Inputs && shared.inputs.is_empty()
        {
            c.push(
                "missing_inputs",
                None,
                None,
                Some(&format!("{field}.inputs")),
                "redeploy_on = \"inputs\" needs the globs whose changes redeploy",
                "add inputs, or use redeploy_on = \"ref\"",
            );
        }
        for pattern in &shared.inputs {
            if let Err(error) = Glob::new(pattern) {
                c.push(
                    "invalid_glob",
                    None,
                    None,
                    Some(&format!("{field}.inputs")),
                    format!("{pattern:?}: {error}"),
                    "fix the glob syntax",
                );
            }
        }
    }
    for profile in &file.profiles {
        for used in &profile.uses_shared {
            if !shared_names.contains(used.as_str()) {
                c.push(
                    "unknown_shared",
                    Some(&profile.name),
                    None,
                    Some("uses_shared"),
                    format!("shared environment {used:?} is not declared"),
                    "declare it in [[shared]] or remove it",
                );
            }
        }
    }
    c.out
}
