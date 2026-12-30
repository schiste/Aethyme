//! Finding the one container an environment made for a component.
//!
//! A container keeps its name while it is stopped, and one can exist that was
//! never recorded (a `run` that failed after creating it). The name alone is
//! no proof of ownership, so only a container carrying all of this
//! component's labels is ever started or removed.

use super::DriverContext;
use crate::environments::engine::EngineCli;
use crate::environments::exec::DriverError;
use crate::environments::spec::Engine;
use crate::managed_services::FullContainerId;
use serde_json::Value;
use std::collections::BTreeMap;

/// The id of this component's container, running or not. `None` when no
/// container has its name; an error when one does that is not ours.
pub(super) fn find_owned(
    engine: &EngineCli,
    ctx: &DriverContext<'_>,
) -> Result<Option<String>, DriverError> {
    let name = ctx.container_name();
    let args: &[&str] = match engine.engine {
        Engine::Container => &["inspect", &name],
        // Without `container`, an image or network of that name would answer.
        _ => &["container", "inspect", &name],
    };
    let printed = match engine.run(args, ctx.cwd(), &BTreeMap::new()) {
        Ok(printed) => printed,
        Err(DriverError::Engine(message)) if says_absent(&message) => return Ok(None),
        Err(error) => return Err(error),
    };
    let found: Vec<Value> = serde_json::from_str(&printed).map_err(|error| {
        DriverError::Engine(format!(
            "{} inspect {name} printed no container list: {error}",
            engine.engine.as_str()
        ))
    })?;
    let Some(container) = found.first() else {
        return Ok(None);
    };
    let labels = match engine.engine {
        Engine::Container => &container["configuration"]["labels"],
        _ => &container["Config"]["Labels"],
    };
    if !ctx
        .labels()
        .iter()
        .all(|(key, value)| labels[*key].as_str() == Some(value))
    {
        return Err(DriverError::Unproven {
            component: ctx.component.name.clone(),
            detail: format!("container {name} exists, and its labels do not name this environment"),
        });
    }
    match engine.engine {
        // Apple's `container` identifies containers by name.
        Engine::Container => Ok(Some(name)),
        _ => container["Id"]
            .as_str()
            .and_then(FullContainerId::parse)
            .map(|id| Some(id.as_str().to_string()))
            .ok_or_else(|| {
                DriverError::Engine(format!(
                    "{} inspect {name} printed no full container id",
                    engine.engine.as_str()
                ))
            }),
    }
}

/// Whether an engine's error says that the container does not exist.
pub(super) fn says_absent(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("no such") || message.contains("not found")
}
