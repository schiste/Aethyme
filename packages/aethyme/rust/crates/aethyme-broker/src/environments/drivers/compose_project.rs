//! Compose project names, files and label overrides.

use super::{ComposeDriver, DriverContext};
use crate::environments::engine::{ComposeCli, EngineCli, resolve};
use crate::environments::exec::DriverError;

// ---------------------------------------------------------------- compose

/// Compose project names: lowercase alphanumerics, `-` and `_`, starting
/// with a letter or digit.
pub fn project_name(namespace: &str) -> String {
    let name: String = namespace
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '-' | '_') => c,
            _ => '-',
        })
        .collect();
    name.trim_start_matches(['-', '_']).to_string()
}

impl ComposeDriver {
    pub(super) fn engine(ctx: &DriverContext<'_>) -> Result<(EngineCli, ComposeCli), DriverError> {
        let engine = resolve(ctx.component.engine)?;
        let compose = engine.compose().map_err(|error| match error {
            DriverError::Unsupported(reason) => {
                DriverError::Unsupported(format!("{}: {reason}", ctx.component.name))
            }
            other => other,
        })?;
        Ok((engine, compose))
    }

    pub(super) fn file_args(ctx: &DriverContext<'_>) -> Vec<String> {
        match &ctx.component.compose_file {
            Some(file) if ctx.cwd().join(file).is_file() => vec!["-f".into(), file.clone()],
            _ => Vec::new(),
        }
    }
}

pub(super) fn yaml_scalar(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}
