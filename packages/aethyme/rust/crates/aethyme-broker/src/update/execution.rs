//! Carrying out a confirmed update.

use super::*;

pub fn bootstrap_install(
    payload: &Path,
    install_dir: &Path,
    manifest_path: &Path,
    target: &str,
) -> Result<UpdateExecutionReport, String> {
    let manifest_bytes = fs::read(manifest_path)
        .map_err(|error| format!("read {}: {error}", manifest_path.display()))?;
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    let artifact = manifest
        .artifact_for_target(target)
        .ok_or_else(|| format!("release manifest has no artifact for {target}"))?;
    let installed_target = artifact.target.clone();
    verify_payload(payload, &manifest.version)?;

    fs::create_dir_all(install_dir)
        .map_err(|error| format!("create {}: {error}", install_dir.display()))?;
    let install_dir = fs::canonicalize(install_dir)
        .map_err(|error| format!("resolve {}: {error}", install_dir.display()))?;
    let managed_root = install_dir.join(".aethyme-managed");
    let receipt = InstallReceipt {
        schema_version: INSTALL_RECEIPT_SCHEMA_VERSION,
        method: "aethyme-installer".into(),
        install_dir: install_dir.clone(),
        managed_root: managed_root.clone(),
        router_path: install_dir.join("aethyme"),
        engine_path: install_dir.join("aethyme-engine-cli"),
        current_link: managed_root.join("current"),
        previous_link: managed_root.join("previous"),
        versions_dir: managed_root.join("versions"),
    };
    receipt.validate().map_err(|error| error.to_string())?;
    fs::create_dir_all(&receipt.managed_root).map_err(|error| {
        format!(
            "create managed installation root {}: {error}",
            receipt.managed_root.display()
        )
    })?;
    let update_lock = acquire_installation_update_lock(&receipt)?;
    let manifest_sha256 = sha256_bytes(&manifest_bytes);
    let (active_bundle, rollback_bundle, gc_service_refresh) = activate_payload_with_completion(
        payload,
        &receipt,
        &manifest.version,
        &manifest_sha256,
        &update_lock,
        || write_receipt(&receipt),
    )?;
    Ok(UpdateExecutionReport {
        manifest_sha256,
        installed_version: manifest.version,
        installed_target,
        router_path: receipt.router_path,
        engine_path: receipt.engine_path,
        active_bundle,
        rollback_bundle,
        quick_test_passed: true,
        repository_next_action: repository_upgrade_next_action(),
        signature_verification: "installer".into(),
        gc_service_refresh,
    })
}

pub fn execute_confirmed_update(confirmation: &str) -> Result<UpdateExecutionReport, String> {
    execute_confirmed_update_with(confirmation, SignatureMode::Auto)
}

/// Install the reviewed plan `confirmation` names, verifying the manifest's
/// signature as `signature` says before anything is downloaded beyond it.
pub fn execute_confirmed_update_with(
    confirmation: &str,
    signature: SignatureMode,
) -> Result<UpdateExecutionReport, String> {
    validate_digest(confirmation, "confirmation")?;
    let executable = std::env::current_exe().map_err(|error| format!("locate aethyme: {error}"))?;
    let installation = detect_installation(&executable);
    if installation.method != InstallationMethod::Installer {
        return Err(format!(
            "self-update is available only for installer-managed binaries; detected {:?}",
            installation.method
        ));
    }
    let receipt_path = installation
        .receipt_path
        .as_ref()
        .ok_or("installer provenance has no receipt")?;
    let receipt = read_receipt(receipt_path)?;
    let update_lock = acquire_installation_update_lock(&receipt)?;
    let plan_path = receipt
        .managed_root
        .join("update-plans")
        .join(format!("{confirmation}.json"));
    let plan_bytes = read_bounded_file(&plan_path, MAX_MANIFEST_BYTES)?;
    let plan: UpdatePlan = serde_json::from_slice(&plan_bytes)
        .map_err(|error| format!("parse {}: {error}", plan_path.display()))?;
    validate_saved_plan(&plan, confirmation, &installation)?;

    let temp = tempfile::tempdir().map_err(|error| format!("create update temp dir: {error}"))?;
    let manifest_path = temp.path().join("release-manifest.json");
    download_to(&plan.manifest_url, &manifest_path)?;
    let manifest_bytes = read_bounded_file(&manifest_path, MAX_MANIFEST_BYTES)?;
    if sha256_bytes(&manifest_bytes) != confirmation {
        return Err(
            "release manifest changed after review; run `aethyme update plan` again".into(),
        );
    }
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    validate_manifest_against_plan(&manifest, &plan)?;
    let signature_verification = verify_manifest_signature(
        &manifest_path,
        &plan.manifest_url,
        &plan.target_version,
        signature,
        temp.path(),
    )?;
    inspect_current_broker_schema(&manifest.compatibility)?;

    let archive_path = temp.path().join(&plan.archive.archive);
    download_to(&plan.archive.url, &archive_path)?;
    let archive_size = fs::metadata(&archive_path)
        .map_err(|error| format!("stat {}: {error}", archive_path.display()))?
        .len();
    if archive_size > MAX_ARCHIVE_BYTES {
        return Err(format!(
            "release archive is {archive_size} bytes; safety limit is {MAX_ARCHIVE_BYTES}"
        ));
    }
    if archive_size != plan.archive.size_bytes {
        return Err(format!(
            "release archive size mismatch: planned {}, downloaded {archive_size}",
            plan.archive.size_bytes
        ));
    }
    let archive_digest = sha256_file(&archive_path)?;
    if archive_digest != plan.archive.sha256 {
        return Err(format!(
            "release archive SHA-256 mismatch: planned {}, downloaded {archive_digest}",
            plan.archive.sha256
        ));
    }
    verify_archive_members(&archive_path)?;
    let payload = temp.path().join(PAYLOAD_DIRECTORY);
    fs::create_dir(&payload).map_err(|error| format!("create payload directory: {error}"))?;
    run_tar(&["-xzf"], &archive_path, Some(&payload))?;
    verify_payload(&payload, &plan.target_version)?;

    let (active_bundle, rollback_bundle, gc_service_refresh) = activate_payload_with_completion(
        &payload,
        &receipt,
        &plan.target_version,
        confirmation,
        &update_lock,
        || {
            fs::remove_file(&plan_path)
                .map_err(|error| format!("remove consumed plan {}: {error}", plan_path.display()))
        },
    )?;
    Ok(UpdateExecutionReport {
        manifest_sha256: confirmation.to_string(),
        installed_version: plan.target_version,
        installed_target: plan.archive.target,
        router_path: receipt.router_path,
        engine_path: receipt.engine_path,
        active_bundle,
        rollback_bundle,
        quick_test_passed: true,
        repository_next_action: repository_upgrade_next_action(),
        signature_verification: signature_verification.into(),
        gc_service_refresh,
    })
}
