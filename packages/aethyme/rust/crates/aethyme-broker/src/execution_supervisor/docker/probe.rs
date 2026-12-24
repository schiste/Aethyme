//! Probing the daemon and resolving images.

use super::*;

pub(in super::super) fn probe(cli: &Connection) -> Result<RuntimeDescription, SupervisorError> {
    let version = json(cli, &strings(&["version", "--format", "{{json .Server}}"]))?;
    let info = json(
        cli,
        &strings(&[
            "info",
            "--format",
            r#"{"id":{{json .ID}},"kernel":{{json .KernelVersion}},"cgroup":{{json .CgroupVersion}},"security":{{json .SecurityOptions}}}"#,
        ]),
    )?;
    let get = |v: &serde_json::Value, k: &str| {
        v[k].as_str()
            .map(str::to_string)
            .ok_or_else(|| SupervisorError::Unsupported(format!("missing runtime {k}")))
    };
    let architecture = get(&version, "Arch")?;
    if get(&version, "Os")? != "linux"
        || !matches!(architecture.as_str(), "arm64" | "amd64")
        || info["cgroup"].as_str() != Some("2")
        || !info["security"].as_array().is_some_and(|v| {
            v.iter().any(|v| {
                v.as_str()
                    .is_some_and(|s| s.contains("seccomp") && s.contains("builtin"))
            })
        })
    {
        return Err(SupervisorError::Unsupported(
            "Linux cgroup2 with builtin seccomp required".into(),
        ));
    }
    Ok(RuntimeDescription {
        native: executable_digest(&std::env::current_exe()?)?,
        client: executable_digest(&cli.cli)?,
        profile: PROFILE.into(),
        endpoint: cli.endpoint.clone(),
        daemon_id: get(&info, "id")?,
        engine: get(&version, "Version")?,
        api: get(&version, "ApiVersion")?,
        kernel: get(&info, "kernel")?,
        architecture,
        components: version["Components"].clone(),
        policy: POLICY.into(),
    })
}

pub(in super::super) fn image(
    cli: &Connection,
    id: &str,
    architecture: &str,
) -> Result<(), SupervisorError> {
    let images = json(cli, &strings(&["image", "inspect", id]))?;
    let image = images
        .as_array()
        .and_then(|v| v.first())
        .ok_or_else(|| SupervisorError::Unsupported("missing pinned image".into()))?;
    if image["Id"].as_str() != Some(id)
        || image["Os"].as_str() != Some("linux")
        || image["Architecture"].as_str() != Some(architecture)
        || image["Config"]["Volumes"]
            .as_object()
            .is_some_and(|v| !v.is_empty())
    {
        return Err(SupervisorError::Unsupported(
            "image identity, architecture or implicit volumes".into(),
        ));
    }
    Ok(())
}

pub(super) fn identity(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}

pub(super) fn container(cli: &Connection, id: &str) -> Result<serde_json::Value, SupervisorError> {
    if !identity(id) {
        return Err(SupervisorError::Tampered(
            "invalid container identity".into(),
        ));
    }
    let values = json(cli, &strings(&["container", "inspect", id]))?;
    values
        .as_array()
        .and_then(|v| v.first())
        .cloned()
        .ok_or_else(|| SupervisorError::Infrastructure("container observation missing".into()))
}
