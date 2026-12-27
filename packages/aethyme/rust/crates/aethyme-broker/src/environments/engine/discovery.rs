//! Finding the container engine to use.

use super::EngineCli;
use crate::environments::exec::DriverError;
use crate::environments::spec::Engine;
use crate::gate_debris::CONTAINER_RUNTIME_ENV;
use std::path::PathBuf;

pub(super) fn find_on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn engine_named(name: &str) -> Option<Engine> {
    Some(match name {
        "docker" => Engine::Docker,
        "podman" => Engine::Podman,
        "container" => Engine::Container,
        "nerdctl" => Engine::Nerdctl,
        _ => return None,
    })
}

pub fn resolve(declared: Option<Engine>) -> Result<EngineCli, DriverError> {
    if let Some(engine) = declared {
        return find_on_path(engine.as_str())
            .map(|program| EngineCli { engine, program })
            .ok_or_else(|| DriverError::Engine(format!("{} is not on PATH", engine.as_str())));
    }
    if let Ok(requested) = std::env::var(CONTAINER_RUNTIME_ENV) {
        let requested = requested.trim();
        if !requested.is_empty() && requested != "none" {
            let path = PathBuf::from(requested);
            let program = if path.components().count() > 1 {
                path.is_file().then_some(path)
            } else {
                find_on_path(requested)
            }
            .ok_or_else(|| {
                DriverError::Engine(format!(
                    "{CONTAINER_RUNTIME_ENV}={requested} is not executable"
                ))
            })?;
            let name = program
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let engine = engine_named(&name).ok_or_else(|| {
                DriverError::Engine(format!(
                    "{CONTAINER_RUNTIME_ENV}={requested}: unknown engine {name:?} (docker, podman, container, nerdctl)"
                ))
            })?;
            return Ok(EngineCli { engine, program });
        }
    }
    [Engine::Docker, Engine::Podman]
        .into_iter()
        .find_map(|engine| {
            find_on_path(engine.as_str()).map(|program| EngineCli { engine, program })
        })
        .ok_or_else(|| {
            DriverError::Engine(
                "no container engine found: install docker or podman, or set engine in environments.toml".into(),
            )
        })
}
