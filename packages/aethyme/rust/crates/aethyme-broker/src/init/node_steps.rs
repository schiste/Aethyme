//! Preparation steps and scripts of Node projects.

use super::*;

/// One Node preparation step. The cache note is emitted as a comment so the
/// shared-store trade-off is visible at the point a customer chooses a policy.
pub(super) fn node_step(
    command: &str,
    offline_command: &str,
    inputs: &str,
    cache: &str,
    cache_note: &str,
) -> String {
    format!(
        "\n[[steps]]\n\
         # {cache_note}\n\
         name = \"javascript-dependencies\"\n\
         command = {command}\n\
         offline_command = {offline_command}\n\
         inputs = {inputs}\n\
         outputs = [\"node_modules/\"]\n\
         cache = \"{cache}\"\n\
         required_for_hooks = true\n"
    )
}

pub(super) fn package_json_scripts(main_root: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(main_root.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut scripts: Vec<String> = value.get("scripts")?.as_object()?.keys().cloned().collect();
    scripts.sort();
    Some(scripts)
}

pub(super) fn node_runner(main_root: &Path) -> NodeRunner {
    if main_root.join("pnpm-lock.yaml").exists() {
        NodeRunner::Pnpm
    } else if main_root.join("yarn.lock").exists() {
        NodeRunner::Yarn
    } else {
        NodeRunner::Npm
    }
}

pub(super) fn node_script_command(main_root: &Path, script: &str) -> String {
    match (node_runner(main_root), script) {
        (NodeRunner::Pnpm, _) => format!("pnpm {script}"),
        (NodeRunner::Yarn, _) => format!("yarn {script}"),
        (NodeRunner::Npm, "test") => "npm test --silent".into(),
        (NodeRunner::Npm, _) => format!("npm run {script} --silent"),
    }
}
