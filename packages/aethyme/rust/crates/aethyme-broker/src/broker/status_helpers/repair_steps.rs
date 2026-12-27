//! The steps that repair a stale local CLI, and their verification.

use super::*;

#[derive(Clone)]
pub(in super::super) struct RepairStepSpec {
    pub(in super::super) component: &'static str,
    pub(in super::super) action: &'static str,
    pub(in super::super) command: Vec<String>,
}

pub(in super::super) struct RepairCommandOutput {
    pub(in super::super) success: bool,
    pub(in super::super) exit_code: Option<i32>,
    pub(in super::super) stdout: String,
    pub(in super::super) stderr: String,
}

pub(in super::super) fn cargo_install_bin_dir() -> PathBuf {
    if let Some(root) = std::env::var_os("CARGO_INSTALL_ROOT") {
        return PathBuf::from(root).join("bin");
    }
    if let Some(home) = std::env::var_os("CARGO_HOME") {
        return PathBuf::from(home).join("bin");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cargo/bin")
}

pub(in super::super) fn local_cli_repair_step_specs(
    source_root: Option<&Path>,
    install_bin: Option<&Path>,
) -> Vec<RepairStepSpec> {
    let source_root = source_root
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "<integration-worktree>".into());
    let install_bin = install_bin
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| "<cargo-install-root>/bin".into());
    [
        ("router", "aethyme-cli", "aethyme"),
        ("engine", "aethyme-engine", "aethyme-engine-cli"),
    ]
    .into_iter()
    .flat_map(|(component, crate_name, binary)| {
        let install = RepairStepSpec {
            component,
            action: "install",
            command: vec![
                "cargo".into(),
                "install".into(),
                "--path".into(),
                format!("{source_root}/packages/aethyme/rust/crates/{crate_name}"),
                "--force".into(),
                "--locked".into(),
            ],
        };
        let verify = RepairStepSpec {
            component,
            action: "verify",
            command: vec![format!("{install_bin}/{binary}"), "--version".into()],
        };
        let verify_active = RepairStepSpec {
            component,
            action: "verify-active",
            command: vec![binary.into(), "--version".into()],
        };
        [install, verify, verify_active]
    })
    .collect()
}

pub(in super::super) fn is_active_version_verification(command: &[String]) -> bool {
    matches!(
        command,
        [binary, flag]
            if matches!(binary.as_str(), "aethyme" | "aethyme-engine-cli")
                && flag == "--version"
    )
}

pub(in super::super) fn active_version_matches(
    command: &[String],
    stdout: &str,
    integration_head: &str,
) -> bool {
    !is_active_version_verification(command)
        || stdout.contains(&integration_head[..7.min(integration_head.len())])
}
