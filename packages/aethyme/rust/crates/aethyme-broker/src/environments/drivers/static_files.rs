//! The static runtime.

use super::{ComponentIdentity, Driver, DriverContext, StaticDriver};
use crate::environments::exec::DriverError;
use crate::environments::identity::Observation;

impl Driver for StaticDriver {
    fn start(&self, ctx: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError> {
        let dir = ctx.component.serve_dir.as_deref().unwrap_or_default();
        if !ctx.cwd().join(dir).is_dir() {
            return Err(DriverError::StartExited {
                component: ctx.component.name.clone(),
                tail: format!("serve_dir {dir:?} does not exist (did build run?)"),
            });
        }
        Ok(ComponentIdentity::None)
    }

    fn stop(&self, _: &DriverContext<'_>, _: &ComponentIdentity) -> Result<(), DriverError> {
        Ok(())
    }

    fn destroy(
        &self,
        ctx: &DriverContext<'_>,
        _: Option<&ComponentIdentity>,
    ) -> Result<(), DriverError> {
        if let Some(text) = &ctx.component.commands.destroy {
            ctx.hook("destroy", text)?;
        }
        Ok(())
    }

    fn observe(&self, _: &DriverContext<'_>, _: &ComponentIdentity) -> Observation {
        Observation::Alive
    }
}
