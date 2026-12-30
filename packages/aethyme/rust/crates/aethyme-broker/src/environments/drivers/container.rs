//! The container runtime.

use super::container_lookup::{find_owned, says_absent};
use super::{
    ComponentIdentity, ContainerDriver, Driver, DriverContext, mismatched, remove_file_if_present,
};
use crate::environments::engine::resolve;
use crate::environments::exec::{DriverError, append_log, io};
use crate::environments::identity::Observation;
use crate::environments::spec::Engine;
use crate::managed_services::FullContainerId;
use std::collections::BTreeMap;

impl Driver for ContainerDriver {
    fn start(&self, ctx: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError> {
        let engine = resolve(ctx.component.engine)?;
        let image = ctx.component.image.as_deref().ok_or_else(|| {
            DriverError::Unsupported(format!("{} has no image", ctx.component.name))
        })?;
        // A stopped container keeps its name and its data, so waking or
        // restarting starts that one; `run` would be refused the name. A
        // changed declaration destroys the container first.
        if let Some(id) = find_owned(&engine, ctx)? {
            append_log(
                &ctx.log(),
                &format!(
                    "[aethyme] {}: {} start {id}\n",
                    ctx.component.name,
                    engine.engine.as_str()
                ),
            );
            engine.run(&["start", &id], ctx.cwd(), &BTreeMap::new())?;
            return Ok(ComponentIdentity::Containers {
                engine: engine.engine,
                project: None,
                ids: vec![id],
            });
        }
        let name = ctx.container_name();
        let mut args: Vec<String> = vec!["run".into(), "-d".into(), "--name".into(), name];
        for (key, value) in ctx.labels() {
            args.extend(["--label".into(), format!("{key}={value}")]);
        }
        if let (Some(port), Some(inner)) = (ctx.port(), ctx.component.container_port) {
            args.extend(["-p".into(), format!("127.0.0.1:{port}:{inner}")]);
        }
        // Values travel in an owner-only env file, never in argv where any
        // local user could read them from the process table.
        let env_file = ctx.directory.join(format!("{}.env", ctx.component.name));
        std::fs::create_dir_all(&ctx.directory).map_err(io("create environment directory"))?;
        let mut vars = ctx.vars();
        for name in &ctx.component.pass_env {
            if let Ok(value) = std::env::var(name) {
                vars.insert(name.clone(), value);
            }
        }
        let body: String = vars
            .iter()
            .filter(|(_, v)| !v.contains('\n'))
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect();
        std::fs::write(&env_file, body).map_err(io("write container env file"))?;
        crate::host_state::protect_host_state_path(&env_file, false)
            .map_err(io("protect env file"))?;
        args.extend(["--env-file".into(), env_file.to_string_lossy().into_owned()]);
        args.push(image.to_string());
        args.extend(ctx.component.args.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        append_log(
            &ctx.log(),
            &format!(
                "[aethyme] {}: {} run {image}\n",
                ctx.component.name,
                engine.engine.as_str()
            ),
        );
        let out = engine.run(&refs, ctx.cwd(), &BTreeMap::new())?;
        let printed = out
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or_default();
        let id = match engine.engine {
            // Apple's `container` identifies containers by name.
            Engine::Container => printed.to_string(),
            _ => FullContainerId::parse(printed)
                .map(|id| id.as_str().to_string())
                .ok_or_else(|| {
                    DriverError::Engine(format!(
                        "{} run printed {printed:?}, not a full container id",
                        engine.engine.as_str()
                    ))
                })?,
        };
        Ok(ComponentIdentity::Containers {
            engine: engine.engine,
            project: None,
            ids: vec![id],
        })
    }

    fn stop(
        &self,
        ctx: &DriverContext<'_>,
        identity: &ComponentIdentity,
    ) -> Result<(), DriverError> {
        let ComponentIdentity::Containers { engine, ids, .. } = identity else {
            return Err(mismatched(ctx, identity));
        };
        let engine = resolve(Some(*engine))?;
        for id in ids {
            engine.run(&["stop", id], ctx.cwd(), &BTreeMap::new())?;
        }
        Ok(())
    }

    fn destroy(
        &self,
        ctx: &DriverContext<'_>,
        identity: Option<&ComponentIdentity>,
    ) -> Result<(), DriverError> {
        let env_file = ctx.directory.join(format!("{}.env", ctx.component.name));
        let recorded = match identity {
            Some(ComponentIdentity::Containers {
                engine,
                project: None,
                ids,
            }) => Some((*engine, ids.as_slice())),
            // Not ours to act on: the labels below find the container.
            _ => None,
        };
        // `start` writes the env file before it asks for a container, so
        // without one and without a record there is none to look for, and no
        // engine is needed to say so.
        if identity.is_some() || env_file.is_file() {
            let engine = resolve(recorded.map(|(engine, _)| engine).or(ctx.component.engine))?;
            for id in recorded.map(|(_, ids)| ids).unwrap_or_default() {
                let one = ComponentIdentity::Containers {
                    engine: engine.engine,
                    project: None,
                    ids: vec![id.clone()],
                };
                if self.observe(ctx, &one) != Observation::Gone {
                    engine.run(&engine.remove_args(id), ctx.cwd(), &BTreeMap::new())?;
                }
            }
            // A container nobody recorded, or one the engine kept.
            if let Some(id) = find_owned(&engine, ctx)? {
                engine.run(&engine.remove_args(&id), ctx.cwd(), &BTreeMap::new())?;
                if find_owned(&engine, ctx)?.is_some() {
                    return Err(DriverError::Engine(format!(
                        "container {} still exists after its removal",
                        ctx.container_name()
                    )));
                }
            }
        }
        let cleanup_result = remove_file_if_present(
            &env_file,
            format!("remove environment secrets for {}", ctx.component.name),
        );
        let hook_result = match &ctx.component.commands.destroy {
            Some(text) => ctx.hook("destroy", text).map(|_| ()),
            None => Ok(()),
        };
        match (cleanup_result, hook_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(cleanup_error), Ok(())) => Err(cleanup_error),
            (Ok(()), Err(hook_error)) => Err(hook_error),
            (Err(cleanup_error), Err(hook_error)) => {
                crate::warn_unrecorded(
                    "remove environment secrets while destroy hook failed",
                    Err::<(), _>(cleanup_error),
                );
                Err(hook_error)
            }
        }
    }

    fn observe(&self, ctx: &DriverContext<'_>, identity: &ComponentIdentity) -> Observation {
        let ComponentIdentity::Containers { engine, ids, .. } = identity else {
            return Observation::Unproven;
        };
        let Ok(engine) = resolve(Some(*engine)) else {
            return Observation::Unproven;
        };
        let mut any = false;
        for id in ids {
            match engine.run(&["inspect", id], ctx.cwd(), &BTreeMap::new()) {
                Ok(_) => any = true,
                Err(DriverError::Engine(message)) if says_absent(&message) => {}
                Err(_) => return Observation::Unproven,
            }
        }
        if any {
            Observation::Alive
        } else {
            Observation::Gone
        }
    }
}
