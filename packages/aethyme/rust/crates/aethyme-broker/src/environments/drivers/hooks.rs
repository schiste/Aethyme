//! The hooks runtime.

use super::{ComponentIdentity, Driver, DriverContext, HooksDriver};
use crate::environments::exec::DriverError;
use crate::environments::identity::Observation;

impl Driver for HooksDriver {
    fn start(&self, _: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError> {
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
        // Nothing runs; "alive" means "provisioned and not yet destroyed",
        // which the store, not the host, knows.
        Observation::Alive
    }
}
