//! Records and repository bindings.

use super::*;

pub(super) fn record(spec: &Spec) -> Result<Record, NativeGateError> {
    Record::decode(
        &serde_json::to_vec(&json!({"schema":SCHEMA_NAME,"spec":spec}))?,
        &[&SCHEMA],
    )
    .map_err(|error| NativeGateError::Canonical(format!("job spec: {error}")))
}

pub(super) fn repository_binding(broker: &Broker, spec: &Spec) -> Result<(), NativeGateError> {
    if broker.main_root_path().canonicalize()?.to_str() != Some(spec.repository_root.as_str())
        || broker
            .repo_handle()
            .git_common_dir()?
            .canonicalize()?
            .to_str()
            != Some(spec.repository_common_dir.as_str())
    {
        return Err(NativeGateError::Binding(
            "broker repository trust namespace",
        ));
    }
    Ok(())
}
