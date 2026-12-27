use super::*;

pub(super) fn found_package(
    input: &ResolveInput<'_>,
    spec: &PackageSpec,
    want: &VersionWant,
    package_dir: PathBuf,
    manifest: Manifest,
    method: Method,
    rest: &[String],
) -> Result<Found, Failure> {
    let script = package_bin(&package_dir, manifest.bin.as_ref(), spec.bin_name())?;
    let mut finalized = finalize(&script, rest, input.path_env)?;
    if matches!(want, VersionWant::Latest) {
        finalized.notes.push(format!(
            "@latest resolved to the installed {}; it is not checked against the registry \
             (resolution never uses the network)",
            manifest.version.as_deref().unwrap_or("copy")
        ));
    }
    Ok(Found {
        finalized,
        method,
        package: Some(PackageInfo {
            name: spec.name.clone(),
            requested: spec.version.clone(),
            version: manifest.version,
            directory: package_dir,
        }),
    })
}

pub(super) fn package_bin(
    package_dir: &Path,
    bin: Option<&serde_json::Value>,
    preferred: &str,
) -> Result<PathBuf, Failure> {
    let relative = match bin {
        Some(serde_json::Value::String(path)) => path.clone(),
        Some(serde_json::Value::Object(map)) if map.len() == 1 => map
            .values()
            .next()
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| failure("invalid_package_json", "the bin entry is not a path"))?,
        Some(serde_json::Value::Object(map)) => map
            .get(preferred)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                let names: Vec<&str> = map.keys().map(String::as_str).collect();
                failure(
                    "ambiguous_bin",
                    format!(
                        "{} declares several binaries ({}) and none is named {preferred}; declare the \
                         binary path in argv instead",
                        package_dir.display(),
                        names.join(", ")
                    ),
                )
            })?,
        _ => {
            return Err(failure(
                "invalid_package_json",
                format!("{} declares no bin", package_dir.join("package.json").display()),
            ));
        }
    };
    let script = package_dir.join(&relative);
    // The bin must stay inside its package, symlinks resolved.
    let inside = match (package_dir.canonicalize(), script.canonicalize()) {
        (Ok(package), Ok(target)) => target.starts_with(&package),
        _ => false,
    };
    if !inside {
        return Err(failure(
            "bin_outside_package",
            format!(
                "{}: bin {relative:?} is missing or resolves outside the package",
                package_dir.display()
            ),
        ));
    }
    Ok(script)
}
