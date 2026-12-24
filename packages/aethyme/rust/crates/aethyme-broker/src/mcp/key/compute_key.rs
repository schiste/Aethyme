use super::*;

pub(super) fn compute_key(inputs: &KeyInputs<'_>) -> Result<String, String> {
    let shared = inputs.entry.mode == Mode::Shared;
    let copy_root = inputs.copy_root;
    let argv: Vec<String> = inputs
        .resolution
        .argv
        .iter()
        .map(|element| {
            if Path::new(element).is_absolute() {
                normalized(element, copy_root)
            } else {
                element.clone()
            }
        })
        .collect();
    let inside = |path: &Path| copy_root.is_some_and(|root| path.starts_with(root));
    // Executables outside the copy are not covered by any tree identity: an
    // upgraded interpreter is a different server.
    let executables: Vec<serde_json::Value> = inputs
        .resolution
        .identity
        .iter()
        .flat_map(|identity| std::iter::once(&identity.file).chain(identity.interpreter.as_ref()))
        .filter(|file| !inside(&file.path))
        .map(|file| {
            serde_json::json!({
                "path": file.path,
                "size": file.size,
                "mtime_s": file.mtime_s,
                "mtime_nsec": file.mtime_nsec,
            })
        })
        .collect();
    // The entry script inside the copy may be ignored build output that no
    // source identity covers: hash its content.
    let entry_script = inputs
        .resolution
        .identity
        .as_ref()
        .map(|identity| &identity.file.path)
        .filter(|path| inside(path))
        .map(|path| identity::content_digest(path));
    // Shared servers also hash the build output directory holding the entry
    // file when no source identity covers it (capped like the file walk).
    let entry_directory = match (
        shared,
        inputs
            .resolution
            .identity
            .as_ref()
            .map(|identity| identity.file.path.as_path())
            .filter(|path| inside(path)),
    ) {
        (true, Some(path)) if inputs.source.is_none_or(|source| !path.starts_with(source)) => {
            match path.parent() {
                Some(directory) => Some(identity::walk_tree_identity(
                    directory,
                    &inputs.caller.limits,
                )?),
                None => None,
            }
        }
        _ => None,
    };
    // Shared servers depend on everything they receive (HOME, XDG_*, PATH
    // select credentials and configuration); direct ones on env_allow.
    let env_values = if shared {
        environment_identity(inputs.environment, &inputs.caller.key_secret)
    } else {
        env_values_identity(inputs.entry, inputs.caller)
    };
    let package = inputs
        .resolution
        .package
        .as_ref()
        .map(|package| serde_json::json!({"name": package.name, "version": package.version}));
    let material = serde_json::json!({
        "version": 2,
        "mode": inputs.entry.mode,
        "transport": inputs.entry.transport,
        "argv": argv,
        "executables": executables,
        "entry_script": entry_script,
        "entry_directory": entry_directory,
        "package": package,
        "lockfiles": inputs.lockfile_identity,
        "cwd": normalized(&inputs.cwd.to_string_lossy(), copy_root),
        "env_inherit": inputs.entry.env_inherit,
        "env_file": inputs.env_file_identity,
        "env_values": env_values,
        "source": inputs.source_identity,
        "flavour": inputs.entry.flavour,
        "repository": inputs.entry.repository.as_ref().map(|anchor| &anchor.identity),
    });
    let bytes = serde_json::to_vec(&material).unwrap_or_default();
    Ok(secret::hmac_hex(&inputs.caller.key_secret, &bytes))
}
