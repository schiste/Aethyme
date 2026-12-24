//! Container options and their validation.

use super::*;

pub(super) fn options(name: &str, image: &str, limits: ResourceLimits) -> Vec<String> {
    let mut a = strings(&[
        "container",
        "create",
        "--name",
        name,
        "--label",
        "aethyme.local.profile=offline-v0",
        "--pull",
        "never",
        "--network",
        "none",
        "--read-only",
        "--init=false",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges:true",
        "--user",
        "65534:65534",
        "--ipc",
        "private",
        "--cgroupns",
        "private",
        "--cpus",
        "1",
        "--no-healthcheck",
        "--log-driver",
        "none",
        "--restart",
        "no",
        "--stop-signal",
        "SIGKILL",
        "--ulimit",
        "nofile=128:128",
        "--ulimit",
        "core=0:0",
    ]);
    a.extend(strings(&[
        "--memory",
        &limits.memory_bytes.to_string(),
        "--memory-swap",
        &limits.memory_bytes.to_string(),
        "--pids-limit",
        &limits.pids.to_string(),
        "--shm-size",
        "1048576",
        "--tmpfs",
        &format!(
            "/tmp:rw,noexec,nosuid,nodev,size={}",
            limits.memory_bytes.min(64 * 1024 * 1024) / 4
        ),
        "--entrypoint",
        "/usr/bin/timeout",
    ]));
    // Image and command are appended only after all resource and mount options.
    debug_assert!(image.starts_with("sha256:"));
    a
}

pub(super) fn validate_container(
    value: &serde_json::Value,
    image: &str,
    limits: ResourceLimits,
    mounts: &BTreeMap<String, (String, bool)>,
) -> Result<(), SupervisorError> {
    let h = &value["HostConfig"];
    let absent_array =
        |name: &str| h[name].is_null() || h[name].as_array().is_some_and(Vec::is_empty);
    let scratch = format!(
        "rw,noexec,nosuid,nodev,size={}",
        limits.memory_bytes.min(64 * 1024 * 1024) / 4
    );
    if value["Config"]["Entrypoint"] != serde_json::json!(["/usr/bin/timeout"])
        || value["Config"]["StopSignal"].as_str() != Some("SIGKILL")
        || value["Config"]["Healthcheck"]["Test"] != serde_json::json!(["NONE"])
        || h["RestartPolicy"]["Name"].as_str() != Some("no")
        || !absent_array("Binds")
        || !absent_array("Devices")
        || !h["PortBindings"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
        || h["Tmpfs"] != serde_json::json!({"/tmp": scratch})
        || h["NanoCpus"].as_u64() != Some(1_000_000_000)
        || h["Init"] != false
        || h["ShmSize"].as_u64() != Some(1_048_576)
        || value["Image"].as_str() != Some(image)
        || value["Config"]["User"].as_str() != Some("65534:65534")
        || h["ReadonlyRootfs"] != true
        || h["Privileged"] != false
        || h["NetworkMode"].as_str() != Some("none")
        || h["PidMode"].as_str() != Some("")
        || h["IpcMode"].as_str() != Some("private")
        || h["CgroupnsMode"].as_str() != Some("private")
        || h["Memory"].as_u64() != Some(limits.memory_bytes)
        || h["MemorySwap"].as_u64() != Some(limits.memory_bytes)
        || h["PidsLimit"].as_u64() != Some(limits.pids as u64)
        || !h["CapDrop"]
            .as_array()
            .is_some_and(|v| v.len() == 1 && v[0].as_str() == Some("ALL"))
        || h["CapAdd"].as_array().is_some_and(|v| !v.is_empty())
        || !h["SecurityOpt"].as_array().is_some_and(|v| {
            v.len() == 1
                && v.iter()
                    .any(|v| v.as_str() == Some("no-new-privileges:true"))
        })
        || h["LogConfig"]["Type"].as_str() != Some("none")
    {
        return Err(SupervisorError::Tampered(
            "actual container policy differs".into(),
        ));
    }
    let observed = value["Mounts"]
        .as_array()
        .ok_or_else(|| SupervisorError::Tampered("missing mounts".into()))?;
    if observed.len() != mounts.len() {
        return Err(SupervisorError::Tampered(
            "unexpected workload mount".into(),
        ));
    }
    for mount in observed {
        let path = mount["Destination"]
            .as_str()
            .ok_or_else(|| SupervisorError::Tampered("mount path".into()))?;
        let expected = mounts
            .get(path)
            .ok_or_else(|| SupervisorError::Tampered("extra workload mount".into()))?;
        if mount["Type"].as_str() != Some("volume")
            || mount["Name"].as_str() != Some(&expected.0)
            || mount["RW"].as_bool() != Some(expected.1)
        {
            return Err(SupervisorError::Tampered("mount policy differs".into()));
        }
    }
    Ok(())
}
