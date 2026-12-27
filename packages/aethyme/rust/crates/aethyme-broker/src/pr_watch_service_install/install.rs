//! Installing an exact set of files.

use super::*;

/// Publish an exact list of bounded service files, then the unit last. The
/// caller owns the purpose-specific plan validation; this shared path performs
/// only secure, no-replace installation and never activates the service.
pub(crate) fn install_exact_files(
    home: &Path,
    directory: &Path,
    unit_path: &Path,
    uid: u32,
    files: &[(&str, &[u8])],
    unit_bytes: &[u8],
) -> io::Result<Vec<PathBuf>> {
    let claim = claim_service_directory(home, directory, uid)?;
    install_exact_files_claimed(home, directory, unit_path, uid, files, unit_bytes, &claim)
}

/// [`install_exact_files`] for a caller that already holds the directory's
/// installer claim (from [`claim_service_directory`]).
pub(crate) fn install_exact_files_claimed(
    home: &Path,
    directory: &Path,
    unit_path: &Path,
    uid: u32,
    files: &[(&str, &[u8])],
    unit_bytes: &[u8],
    _claim: &crate::file_lock::ExclusiveFileLock,
) -> io::Result<Vec<PathBuf>> {
    let relative = directory
        .strip_prefix(home)
        .map_err(|_| invalid("service helpers are outside the reviewed home"))?;
    for (name, _) in files {
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            return Err(invalid("service file names must be single path components"));
        }
    }
    let root = ensure_directories(home, relative, uid, true)?;
    let unit_parent = unit_path
        .parent()
        .ok_or_else(|| invalid("service unit has no parent"))?;
    ensure_directories(
        home,
        unit_parent
            .strip_prefix(home)
            .map_err(|_| invalid("service unit is outside the reviewed home"))?,
        uid,
        false,
    )?;
    let mut created = Vec::new();
    for (name, content) in files {
        let path = root.join(name);
        if publish(&path, content, &root, uid)? {
            created.push(path);
        }
    }
    // Unit publication is last. Installation never invokes launchctl.
    if publish(unit_path, unit_bytes, &root, uid)? {
        created.push(unit_path.to_path_buf());
    }
    Ok(created)
}

pub(crate) fn install(plan: &Plan, confirmation: &str) -> io::Result<Vec<PathBuf>> {
    if confirmation != plan.digest {
        return Err(invalid(
            "service installation requires the exact plan digest",
        ));
    }
    // SAFETY: geteuid has no pointer arguments and only reads this process uid.
    if plan.uid != unsafe { libc::geteuid() } {
        return Err(invalid("service plan must belong to the current user"));
    }
    let expected = Plan::new(
        &plan.repository,
        &plan.repository_uuid,
        &plan.home,
        &plan.broker,
        &plan.python,
        plan.interval_seconds,
        plan.uid,
    )?;
    let encoded = serde_json::to_vec(plan).map_err(io::Error::other)?;
    if encoded != serde_json::to_vec(&expected).map_err(io::Error::other)? {
        return Err(invalid(
            "service plan changed; recompute and review it before installing",
        ));
    }
    let mut files = script_contents()
        .into_iter()
        .map(|(name, content)| (name, content.as_bytes()))
        .collect::<Vec<_>>();
    files.push(("plan.json", encoded.as_slice()));
    install_exact_files(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &files,
        plan.unit.as_bytes(),
    )
}
