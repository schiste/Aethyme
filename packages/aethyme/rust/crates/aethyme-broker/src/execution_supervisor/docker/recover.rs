//! Inspecting and recovering owned containers.

use super::*;

pub(super) fn inspect_owned(
    cli: &Connection,
    object: &crate::execution_resources::Object,
    generation: &str,
) -> Result<bool, SupervisorError> {
    use crate::execution_resources::ObjectKind;
    let id = object.id.as_ref().ok_or_else(|| {
        SupervisorError::Inconclusive(
            "unacknowledged daemon creation; capacity remains reserved".into(),
        )
    })?;
    let (kind, filter, format) = match object.kind {
        ObjectKind::Container => ("container", format!("id={id}"), "{{.ID}}"),
        ObjectKind::Volume => ("volume", format!("name={id}"), "{{.Name}}"),
    };
    let mut args = strings(&[kind, "ls"]);
    if object.kind == ObjectKind::Container {
        args.extend(strings(&["--all", "--no-trunc"]));
    }
    args.extend(strings(&["--filter", &filter, "--format", format]));
    let list = ok(cli, &args)?;
    if !list.lines().any(|value| value == id) {
        return Ok(false);
    }
    let value = if object.kind == ObjectKind::Container {
        container(cli, id)?
    } else {
        let value: serde_json::Value =
            serde_json::from_str(&ok(cli, &strings(&["volume", "inspect", id]))?)?;
        value
            .as_array()
            .and_then(|v| v.first())
            .cloned()
            .ok_or_else(|| SupervisorError::Tampered("volume inspection".into()))?
    };
    let valid = match object.kind {
        ObjectKind::Container => {
            value["Id"].as_str() == Some(id)
                && value["Name"].as_str() == Some(&format!("/{}", object.name))
                && value["Config"]["Labels"]["aethyme.local.generation"].as_str()
                    == Some(generation)
        }
        ObjectKind::Volume => {
            value["Name"].as_str() == Some(id)
                && value["Driver"].as_str() == Some("local")
                && value["Labels"]["aethyme.local.generation"].as_str() == Some(generation)
        }
    };
    if !valid {
        return Err(SupervisorError::Tampered(
            "cleanup identity/generation changed".into(),
        ));
    }
    Ok(true)
}

pub(in super::super) fn recover(
    cli: &Connection,
    run: &mut crate::execution_resources::Run,
) -> Result<(), SupervisorError> {
    if run.journal.endpoint != cli.endpoint {
        return Err(SupervisorError::Tampered("cleanup endpoint changed".into()));
    }
    let mut objects = run.journal.objects.clone();
    // Containers precede volumes so attached readers cannot outlive removal.
    objects.sort_by_key(|o| {
        if o.kind == crate::execution_resources::ObjectKind::Container {
            0
        } else {
            1
        }
    });
    for object in objects {
        if object.removed {
            continue;
        }
        let id = object.id.as_ref().ok_or_else(|| {
            SupervisorError::Inconclusive(
                "creation acknowledgement missing; explicit quiescence reconciliation required"
                    .into(),
            )
        })?;
        if inspect_owned(cli, &object, &object.generation)? {
            match object.kind {
                crate::execution_resources::ObjectKind::Container => {
                    ok(cli, &strings(&["container", "rm", "--force", id]))?;
                }
                crate::execution_resources::ObjectKind::Volume => {
                    ok(cli, &strings(&["volume", "rm", id]))?;
                }
            }
        }
        run.removed(object.kind, id)?;
    }
    run.cleaned()?;
    run.release_clean()?;
    Ok(())
}
