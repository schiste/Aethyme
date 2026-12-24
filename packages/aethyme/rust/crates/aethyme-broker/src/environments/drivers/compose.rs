//! The compose runtime.

use super::{
    ComponentIdentity, ComposeDriver, Driver, DriverContext, mismatched, project_name,
    remove_file_if_present, remove_project_container_with_retry,
};
use crate::environments::exec::{DriverError, append_log};
use crate::environments::identity::Observation;
use std::collections::BTreeMap;

impl Driver for ComposeDriver {
    fn start(&self, ctx: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError> {
        let (engine, compose) = Self::engine(ctx)?;
        let project = project_name(&ctx.bindings.namespace);
        let labels = Self::labels_override(&compose, ctx, &project)?;
        let mut args: Vec<String> = vec!["-p".into(), project.clone()];
        args.extend(Self::file_args(ctx));
        args.extend(["-f".into(), labels.to_string_lossy().into_owned()]);
        args.extend(["up".into(), "-d".into()]);
        args.extend(ctx.component.services.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        append_log(
            &ctx.log(),
            &format!(
                "[aethyme] {}: compose {}\n",
                ctx.component.name,
                args.join(" ")
            ),
        );
        let started = compose.run(&refs, ctx.cwd(), &ctx.vars());
        // Record whatever exists even if `up` failed half-way: destroy must
        // be able to find it.
        let ids = Self::project_ids(&engine, ctx, &project)?;
        started?;
        Ok(ComponentIdentity::Containers {
            engine: engine.engine,
            project: Some(project),
            ids,
        })
    }

    fn stop(
        &self,
        ctx: &DriverContext<'_>,
        identity: &ComponentIdentity,
    ) -> Result<(), DriverError> {
        let ComponentIdentity::Containers {
            project: Some(project),
            ..
        } = identity
        else {
            return Err(mismatched(ctx, identity));
        };
        let (_, compose) = Self::engine(ctx)?;
        compose.run(&["-p", project, "stop"], ctx.cwd(), &ctx.vars())?;
        Ok(())
    }

    fn destroy(
        &self,
        ctx: &DriverContext<'_>,
        identity: Option<&ComponentIdentity>,
    ) -> Result<(), DriverError> {
        let project = match identity {
            Some(ComponentIdentity::Containers {
                project: Some(project),
                ..
            }) => project.clone(),
            _ => project_name(&ctx.bindings.namespace),
        };
        let (engine, compose) = Self::engine(ctx)?;
        // `down` by project name works without the compose file, so a
        // missing worktree does not strand the project.
        let down = ["-p", project.as_str(), "down", "-v", "--remove-orphans"];
        compose.run(&down, ctx.cwd(), &ctx.vars())?;
        // `down` leaves containers it did not create from a service, such
        // as a still-running `compose run` one-off a killed hook started
        // under this project. They carry this project's exact label, so
        // they are ours: remove them, then `down` again so the network and
        // volumes they held go too.
        let stragglers = Self::project_ids(&engine, ctx, &project)?;
        if !stragglers.is_empty() {
            for id in &stragglers {
                remove_project_container_with_retry(
                    id,
                    |id| {
                        engine
                            .run(&engine.remove_args(id), ctx.cwd(), &BTreeMap::new())
                            .map(|_| ())
                    },
                    || Self::project_ids(&engine, ctx, &project),
                )?;
            }
            append_log(
                &ctx.log(),
                &format!(
                    "[aethyme] {}: removed {} container(s) of compose project {project} that down left behind\n",
                    ctx.component.name,
                    stragglers.len()
                ),
            );
            compose.run(&down, ctx.cwd(), &ctx.vars())?;
        }
        let left = Self::project_ids(&engine, ctx, &project)?;
        if !left.is_empty() {
            return Err(DriverError::Engine(format!(
                "compose project {project} still has {} container(s) after down",
                left.len()
            )));
        }
        if let Some(text) = &ctx.component.commands.destroy {
            ctx.hook("destroy", text)?;
        }
        remove_file_if_present(
            &ctx.directory
                .join(format!("{}.compose-labels.yml", ctx.component.name)),
            format!("remove generated compose labels for {}", ctx.component.name),
        )?;
        Ok(())
    }

    fn observe(&self, ctx: &DriverContext<'_>, identity: &ComponentIdentity) -> Observation {
        let ComponentIdentity::Containers {
            project: Some(project),
            ..
        } = identity
        else {
            return Observation::Unproven;
        };
        match Self::engine(ctx).and_then(|(engine, _)| Self::project_ids(&engine, ctx, project)) {
            Ok(ids) if ids.is_empty() => Observation::Gone,
            Ok(_) => Observation::Alive,
            Err(_) => Observation::Unproven,
        }
    }
}
