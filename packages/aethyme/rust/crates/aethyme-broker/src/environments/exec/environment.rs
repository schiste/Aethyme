//! The variables and command a hook runs with.

use super::{Bindings, INHERITED_VARIABLES};
use crate::environments::compile::{CompiledComponent, CompiledEnvironment};
use crate::environments::validate::env_suffix;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// The `AETHYME_ENV_*` variables plus the component's own `env`, for one
/// command of one component. `pass_env` is applied by [`command`].
pub fn environment_variables(
    environment: &CompiledEnvironment,
    component: &CompiledComponent,
    bindings: &Bindings,
    attempt: u32,
) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    vars.insert("AETHYME_ENV_ID".to_string(), environment.env_id.clone());
    vars.insert("AETHYME_ENV_NAMESPACE".into(), bindings.namespace.clone());
    vars.insert(
        "AETHYME_ENV_COMPOSE_PROJECT".into(),
        super::super::drivers::project_name(&bindings.namespace),
    );
    vars.insert("AETHYME_ENV_PROFILE".into(), environment.profile.clone());
    vars.insert(
        "AETHYME_ENV_WORKTREE".into(),
        bindings.worktree.to_string_lossy().into_owned(),
    );
    vars.insert("AETHYME_ENV_COMPONENT".into(), component.name.clone());
    vars.insert(
        "AETHYME_ENV_HOOK_ATTEMPT".into(),
        attempt.max(1).to_string(),
    );
    for (name, port) in &bindings.ports {
        let suffix = env_suffix(name);
        vars.insert(format!("AETHYME_ENV_PORT_{suffix}"), port.to_string());
        let entry_path = environment
            .components
            .iter()
            .find(|c| &c.name == name)
            .and_then(|c| c.entry_path.as_deref());
        vars.insert(
            format!("AETHYME_ENV_URL_{suffix}"),
            super::super::compile::component_url(port, entry_path),
        );
    }
    for (name, receipt) in &bindings.receipts {
        vars.insert(
            format!("AETHYME_ENV_RECEIPT_{}", env_suffix(name)),
            receipt.to_string(),
        );
    }
    // Export scalar receipt fields as separate variables. Ambiguous names are
    // omitted rather than choosing one receipt or overwriting a reserved value.
    let mut fields: BTreeMap<String, Option<String>> = BTreeMap::new();
    for (name, receipt) in &bindings.receipts {
        let Some(object) = receipt.as_object() else {
            continue;
        };
        for (key, value) in object {
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            let value = match value {
                Value::String(value) if !value.contains('\0') => value.clone(),
                Value::Bool(_) | Value::Number(_) => value.to_string(),
                _ => continue,
            };
            let variable = format!(
                "AETHYME_ENV_{}_{}",
                env_suffix(name),
                key.to_ascii_uppercase()
            );
            fields
                .entry(variable)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(value));
        }
    }
    for (name, value) in fields {
        let reserved = name == "AETHYME_ENV_TEMPLATE_ID"
            || environment.components.iter().any(|other| {
                let suffix = env_suffix(&other.name);
                name == format!("AETHYME_ENV_PORT_{suffix}")
                    || name == format!("AETHYME_ENV_URL_{suffix}")
                    || name == format!("AETHYME_ENV_RECEIPT_{suffix}")
            });
        if let Some(value) = value
            && !reserved
        {
            vars.entry(name).or_insert(value);
        }
    }
    if let Some(id) = bindings.template_ids.get(&component.name) {
        vars.insert("AETHYME_ENV_TEMPLATE_ID".into(), id.clone());
    }
    for (key, value) in &component.env {
        vars.insert(key.clone(), value.clone());
    }
    vars
}

/// `sh -c <text>` from `cwd` with a cleared environment: the inherited
/// allowlist, then `pass_env`, then `vars`.
pub fn command(
    text: &str,
    cwd: &Path,
    pass_env: &[String],
    vars: &BTreeMap<String, String>,
) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(text).current_dir(cwd).env_clear();
    for name in INHERITED_VARIABLES
        .iter()
        .copied()
        .chain(pass_env.iter().map(String::as_str))
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.envs(vars);
    command
}
