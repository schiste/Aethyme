//! Compiling components and ordering them.

use super::{CompiledComponent, ComponentCommands, DEFAULT_STOP_GRACE_SECONDS};
use crate::environments::spec::{ComponentSpec, EnvironmentsFile, Runtime};
use crate::environments::validate::declared_engine;

pub(crate) fn compile_component(
    file: &EnvironmentsFile,
    component: &ComponentSpec,
) -> CompiledComponent {
    let engine = match component.runtime {
        Runtime::Compose | Runtime::Container => declared_engine(file, component),
        _ => None,
    };
    CompiledComponent {
        name: component.name.clone(),
        runtime: component.runtime,
        depends_on: component.depends_on.clone(),
        commands: ComponentCommands {
            build: component.build.clone(),
            provision: component.provision.clone(),
            start: component.start.clone(),
            stop: component.stop.clone(),
            destroy: component.destroy.clone(),
            template: component.template.clone(),
            template_destroy: component.template_destroy.clone(),
            activity_probe: component.activity_probe.clone(),
        },
        health: component.health.clone(),
        port_key: component.listen.then(|| port_key(&component.name)),
        extra_port_keys: component
            .ports
            .iter()
            .map(|name| port_key(&format!("{}_{name}", component.name)))
            .collect(),
        routed: component.routed(),
        env: component.env.clone(),
        injected_env: Default::default(),
        pass_env: component.pass_env.clone(),
        stop_grace_seconds: component
            .stop_grace_seconds
            .unwrap_or(DEFAULT_STOP_GRACE_SECONDS),
        hook_timeout_seconds: component.hook_timeout_seconds,
        engine,
        compose_file: component.file.clone(),
        services: component.services.clone(),
        image: component.image.clone(),
        args: component.args.clone(),
        container_port: component.container_port,
        serve_dir: component.serve_dir.clone(),
        entry_path: component.entry_path.clone(),

        spa_fallback: component.spa_fallback,
        cache_inputs: component.cache_inputs.clone(),
        build_output: component.build_output.clone(),
        cache_env: component.cache_env.clone(),
        template_inputs: component.template_inputs.clone(),
        template_keep: component.template_keep,
        optional: component.optional,
        enabled_by: component.enabled_by.clone(),
        paths: component.paths.clone(),
    }
}

impl CompiledComponent {
    /// The deadline for one of this component's hooks: its own
    /// `hook_timeout_seconds`, else `default`.
    pub fn hook_timeout(&self, default: std::time::Duration) -> std::time::Duration {
        self.hook_timeout_seconds
            .map_or(default, std::time::Duration::from_secs)
    }
}

pub fn port_key(component: &str) -> String {
    format!("port_{component}")
}

/// Kahn's algorithm, ties broken by declaration order so the result is
/// deterministic. `None` on a cycle or a dangling dependency.
pub fn topological_order(components: &[ComponentSpec]) -> Option<Vec<&ComponentSpec>> {
    let mut remaining: Vec<&ComponentSpec> = components.iter().collect();
    let mut placed: Vec<&ComponentSpec> = Vec::with_capacity(components.len());
    while !remaining.is_empty() {
        let ready = remaining.iter().position(|candidate| {
            candidate
                .depends_on
                .iter()
                .all(|dependency| placed.iter().any(|done| &done.name == dependency))
        })?;
        placed.push(remaining.remove(ready));
    }
    Some(placed)
}
