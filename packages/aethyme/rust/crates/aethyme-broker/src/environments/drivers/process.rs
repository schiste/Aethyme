//! The process runtime.

use super::{ComponentIdentity, Driver, DriverContext, ProcessDriver, mismatched, terminate_group};
use crate::environments::exec::{self, DriverError, append_log, io, log_tail};
use crate::environments::identity::{Observation, ProcessIdentity};
use crate::environments::logs::open_for_append;
use std::process::Stdio;
use std::time::Duration;

impl Driver for ProcessDriver {
    fn start(&self, ctx: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError> {
        let text = ctx.component.commands.start.as_deref().ok_or_else(|| {
            DriverError::Unsupported(format!("{} has no start command", ctx.component.name))
        })?;
        let log = open_for_append(&ctx.log()).map_err(io("open component log"))?;
        let mut command = exec::command(text, ctx.cwd(), &ctx.component.pass_env, &ctx.vars());
        command
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(io("clone log handle"))?)
            .stderr(log);
        {
            use std::os::unix::process::CommandExt as _;
            // Its own group, so stop signals exactly what this start created.
            command.process_group(0);
        }
        append_log(
            &ctx.log(),
            &format!("[aethyme] {}: start\n", ctx.component.name),
        );
        let mut child = command
            .spawn()
            .map_err(io(format!("start {}", ctx.component.name)))?;
        let pid = child.id() as i32;
        let identity = ProcessIdentity::capture(pid);
        // Reap the child whenever it exits so it never lingers as a zombie of
        // a long-lived parent (the supervisor). Identity outlives the handle.
        std::thread::spawn(move || {
            crate::warn_unrecorded("reap environment component process", child.wait());
        });
        match identity {
            Some(identity) => Ok(ComponentIdentity::Process(identity)),
            None => Err(DriverError::StartExited {
                component: ctx.component.name.clone(),
                tail: log_tail(&ctx.log()),
            }),
        }
    }

    fn stop(
        &self,
        ctx: &DriverContext<'_>,
        identity: &ComponentIdentity,
    ) -> Result<(), DriverError> {
        let ComponentIdentity::Process(process) = identity else {
            return Err(mismatched(ctx, identity));
        };
        match process.observe() {
            Observation::Gone => return Ok(()),
            Observation::Unproven => {
                return Err(DriverError::Unproven {
                    component: ctx.component.name.clone(),
                    detail: format!("pid {} / pgid {}", process.pid, process.pgid),
                });
            }
            Observation::Alive => {}
        }
        if let Some(text) = &ctx.component.commands.stop {
            // A declared stop runs first; signals follow only if it did not
            // finish the job.
            if let Err(error) = ctx.hook("stop", text) {
                append_log(
                    &ctx.log(),
                    &format!("[aethyme] stop hook failed: {error}\n"),
                );
            }
        }
        terminate_group(
            process.pgid,
            Duration::from_secs(ctx.component.stop_grace_seconds),
        )
        .map_err(|detail| DriverError::Unproven {
            component: ctx.component.name.clone(),
            detail,
        })
    }

    fn destroy(
        &self,
        ctx: &DriverContext<'_>,
        identity: Option<&ComponentIdentity>,
    ) -> Result<(), DriverError> {
        if let Some(identity) = identity {
            self.stop(ctx, identity)?;
        }
        if let Some(text) = &ctx.component.commands.destroy {
            ctx.hook("destroy", text)?;
        }
        Ok(())
    }

    fn observe(&self, _: &DriverContext<'_>, identity: &ComponentIdentity) -> Observation {
        match identity {
            ComponentIdentity::Process(process) => process.observe(),
            _ => Observation::Unproven,
        }
    }
}
