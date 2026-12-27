//! Describing and reading installation records.

use super::*;

impl InstallationRecord {
    /// The digest `uninstall` must be confirmed with: the recorded plan's,
    /// or the unit file's when no plan is recorded.
    pub(super) fn confirmation_digest(&self) -> Option<&str> {
        if self.plan_bytes.is_some() {
            self.plan_digest.as_deref()
        } else {
            self.unit_digest.as_deref()
        }
    }

    pub(super) fn describe(&self, label: crate::scheduled_service::launchd::LabelState) -> Value {
        json!({
            "recorded_plan_digest": self.plan_digest,
            "recorded_runtime_version": self.runtime_version,
            "recorded_runtime_present": self.runtime_present(),
            "plan_file": if self.plan_bytes.is_some() { "present" } else { "missing" },
            "unit_file": if self.unit_present { "present" } else { "missing" },
            "recorded_unit_digest": self.unit_digest,
            "scheduler_state": label_state_name(label),
            "replaceable": self.dead_reason(label).is_some(),
            "replaceable_because": self.dead_reason(label),
        })
    }
}

pub(super) fn label_state_name(
    label: crate::scheduled_service::launchd::LabelState,
) -> &'static str {
    use crate::scheduled_service::launchd::LabelState;
    match label {
        LabelState::Loaded => "loaded",
        LabelState::NotLoaded => "not_loaded",
        LabelState::Unknown => "unknown",
    }
}

/// Read what is recorded under this repository's service namespace.
pub(crate) fn read_record(home: &Path, uuid: &str, uid: u32) -> io::Result<InstallationRecord> {
    let directory = expected_directory(home, uuid);
    let label = format!("com.aethyme.gc-sweep.{uuid}");
    let unit_path = home.join(UNIT_DIRECTORY).join(format!("{label}.plist"));
    let plan_bytes = match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() => {
            crate::pr_watch_service_install::existing(&directory.join("plan.json"), uid)?
                .map(|(bytes, _)| bytes)
        }
        Ok(_) => return Err(invalid("GC service directory is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let recorded: Option<Value> = plan_bytes
        .as_deref()
        .and_then(|bytes| serde_json::from_slice(bytes).ok());
    let field = |name: &str| {
        recorded
            .as_ref()
            .and_then(|value| value.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let unit_present = match fs::symlink_metadata(&unit_path) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let unit_digest = if unit_present {
        crate::pr_watch_service_install::existing(&unit_path, uid)
            .ok()
            .flatten()
            .map(|(bytes, _)| digest(&bytes))
    } else {
        None
    };
    Ok(InstallationRecord {
        directory,
        unit_path,
        label,
        uid,
        plan_digest: field("digest"),
        runtime_version: field("runtime_version"),
        router: field("router").map(PathBuf::from),
        managed_root: field("managed_root").map(PathBuf::from),
        plan_bytes,
        unit_present,
        unit_digest,
    })
}
