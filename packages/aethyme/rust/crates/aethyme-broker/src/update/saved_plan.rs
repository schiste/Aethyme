//! Saving a plan and checking it against its manifest.

use super::*;

pub(super) fn persist_update_plan(plan: &UpdatePlan) -> Result<Option<PathBuf>, String> {
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Ok(None);
    }
    let root = plan
        .installation
        .managed_root
        .as_ref()
        .ok_or("installer update plan has no managed root")?;
    let directory = root.join("update-plans");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("create {}: {error}", directory.display()))?;
    let destination = directory.join(format!("{}.json", plan.manifest_sha256));
    let mut encoded =
        serde_json::to_vec_pretty(plan).map_err(|error| format!("encode update plan: {error}"))?;
    encoded.push(b'\n');
    let mut temporary = tempfile::NamedTempFile::new_in(&directory)
        .map_err(|error| format!("create update plan temp file: {error}"))?;
    temporary
        .write_all(&encoded)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| format!("write update plan: {error}"))?;
    temporary
        .persist(&destination)
        .map_err(|error| format!("publish {}: {}", destination.display(), error.error))?;
    Ok(Some(destination))
}

pub(super) fn validate_saved_plan(
    plan: &UpdatePlan,
    confirmation: &str,
    installation: &InstallationProvenance,
) -> Result<(), String> {
    if plan.schema_version != UPDATE_PLAN_SCHEMA_VERSION {
        return Err(format!(
            "unsupported saved update plan schema {}",
            plan.schema_version
        ));
    }
    if plan.manifest_sha256 != confirmation {
        return Err("saved update plan does not match the confirmed manifest digest".into());
    }
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Err(format!(
            "saved update action {:?} is not executable",
            plan.action
        ));
    }
    if plan.current_version != env!("CARGO_PKG_VERSION") {
        return Err(format!(
            "running version moved since planning: planned {}, running {}",
            plan.current_version,
            env!("CARGO_PKG_VERSION")
        ));
    }
    if &plan.installation != installation {
        return Err("installation provenance changed since planning".into());
    }
    Ok(())
}

pub(super) fn validate_manifest_against_plan(
    manifest: &ReleaseManifest,
    plan: &UpdatePlan,
) -> Result<(), String> {
    if manifest.release_channel != plan.channel.as_str()
        || manifest.version != plan.target_version
        || manifest.source_sha != plan.source_sha
        || manifest.compatibility != plan.compatibility
    {
        return Err("confirmed manifest no longer matches the reviewed update plan".into());
    }
    let artifact = manifest
        .artifact_for_target(&plan.archive.target)
        .ok_or("confirmed manifest no longer supports the planned target")?;
    if artifact.archive != plan.archive.archive
        || artifact.sha256 != plan.archive.sha256
        || artifact.size_bytes != plan.archive.size_bytes
    {
        return Err(
            "confirmed manifest artifact no longer matches the reviewed update plan".into(),
        );
    }
    Ok(())
}

pub(super) fn parse_valid_manifest(bytes: &[u8]) -> Result<ReleaseManifest, String> {
    let manifest: ReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|error| format!("parse release manifest: {error}"))?;
    manifest
        .validate()
        .map_err(|error| format!("invalid release manifest: {error}"))?;
    Ok(manifest)
}
