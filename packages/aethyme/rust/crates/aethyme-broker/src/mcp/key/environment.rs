use super::*;

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The server's environment: the default inherited set (unless
/// `env_inherit = "none"`), then `env_allow`, then the env file (which wins),
/// then a parsed shim's `NODE_PATH`, prepended as the shim would.
pub fn server_environment(
    inherit: EnvInherit,
    allow: &[String],
    caller_env: &[(OsString, OsString)],
    file: &[(String, String)],
    node_path: Option<&str>,
) -> Vec<(OsString, OsString)> {
    fn set(environment: &mut Vec<(OsString, OsString)>, name: OsString, value: OsString) {
        environment.retain(|(existing, _)| *existing != name);
        environment.push((name, value));
    }
    let mut environment: Vec<(OsString, OsString)> = Vec::new();
    if inherit == EnvInherit::Default {
        for (name, value) in caller_env {
            if name.to_str().is_some_and(inherited_by_default) {
                set(&mut environment, name.clone(), value.clone());
            }
        }
    }
    for wanted in allow {
        if let Some((name, value)) = caller_env.iter().find(|(name, _)| name == wanted.as_str()) {
            set(&mut environment, name.clone(), value.clone());
        }
    }
    for (name, value) in file {
        set(
            &mut environment,
            OsString::from(name),
            OsString::from(value),
        );
    }
    if let Some(node_path) = node_path {
        let existing = environment
            .iter()
            .find(|(name, _)| name == "NODE_PATH")
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty());
        let mut value = OsString::from(node_path);
        if let Some(existing) = existing {
            value.push(":");
            value.push(existing);
        }
        set(&mut environment, OsString::from("NODE_PATH"), value);
    }
    environment
}
