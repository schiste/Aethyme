//! Validating the gate configuration.

use super::*;

pub(super) fn validate_gates(main_root: &Path) -> Check {
    match crate::gates::load_gates(main_root) {
        Ok(gates) => match aethyme_config::resolve_config_path(
            &main_root.join(aethyme_config::CONFIG_DIR),
            "gates",
        ) {
            Ok(Some(path)) => {
                let Some(name) = path.file_name() else {
                    return Check {
                        id: "certify.gates",
                        status: CheckStatus::Fail,
                        detail: "cannot determine the resolved gates configuration path".into(),
                    };
                };
                let relpath = format!(
                    "{}/{name}",
                    aethyme_config::CONFIG_DIR,
                    name = name.to_string_lossy()
                );
                match crate::GitRepo::discover(main_root)
                    .and_then(|repository| repository.is_tracked(&relpath))
                {
                    Ok(true) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Pass,
                        detail: format!("gates.toml valid — {} gate(s), cheap-first", gates.len()),
                    },
                    Ok(false) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Warn,
                        detail: format!(
                            "gates.toml valid — {} gate(s), but .aethyme/gates.toml is untracked and will be absent from spawned worktrees and submitted trees; review and commit it",
                            gates.len()
                        ),
                    },
                    Err(error) => Check {
                        id: "certify.gates",
                        status: CheckStatus::Fail,
                        detail: format!("cannot determine whether gates.toml is tracked: {error}"),
                    },
                }
            }
            Ok(None) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: "gates configuration disappeared during validation".into(),
            },
            Err(error) => Check {
                id: "certify.gates",
                status: CheckStatus::Fail,
                detail: format!("cannot resolve gates configuration for tracking check: {error}"),
            },
        },
        Err(crate::gates::GateConfigError::Missing(_)) => Check {
            id: "certify.gates",
            status: CheckStatus::Warn,
            detail: "no gates.toml — broker runs in conflict-only mode (no verification)".into(),
        },
        Err(err) => Check {
            id: "certify.gates",
            status: CheckStatus::Fail,
            detail: format!("gates.toml invalid: {err}"),
        },
    }
}
