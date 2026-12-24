use super::*;

pub(super) fn resolve_package(
    input: &ResolveInput<'_>,
    spec: &PackageSpec,
    rest: &[String],
) -> Result<Found, Failure> {
    let want = version_want(spec.version.as_deref())?;
    let mut seen_versions: Vec<String> = Vec::new();

    // node_modules up to the project root, nearest first.
    for dir in project_directories(input.cwd) {
        let package_dir = dir.join("node_modules").join(&spec.name);
        let Some(manifest) = read_manifest(&package_dir) else {
            continue;
        };
        if want.accepts(manifest.version.as_deref()) {
            return found_package(
                input,
                spec,
                &want,
                package_dir,
                manifest,
                Method::InstalledPackage,
                rest,
            );
        }
        seen_versions.extend(manifest.version);
    }

    // A plain `.bin` link still serves an unversioned request.
    if matches!(want, VersionWant::Any)
        && let Some(script) = find_bin(input.cwd, spec.bin_name())
    {
        return Ok(Found {
            finalized: finalize(&script, rest, input.path_env)?,
            method: Method::NodeModulesBin,
            package: None,
        });
    }

    let requested = spec
        .version
        .as_deref()
        .map(|version| format!("@{version}"))
        .unwrap_or_default();

    // npm's npx cache: only for a pinned version, or when the entry allows an
    // arbitrary cached copy for an unpinned one.
    if !want.pinned() && !input.allow_cached {
        return Err(failure(
            "unpinned",
            format!(
                "not resolved: unpinned. {}{requested} has no install under node_modules between \
                 {} and its project root, and the entry neither pins a version nor sets \
                 allow_cached = true, so no cached copy is used; the declared command is kept",
                spec.name,
                input.cwd.display()
            ),
        ));
    }
    if let Some(cache) = input.npm_cache {
        let mut best: Option<(Option<semver::Version>, PathBuf, Manifest)> = None;
        if let Ok(entries) = std::fs::read_dir(cache.join("_npx")) {
            for entry in entries.flatten() {
                let package_dir = entry.path().join("node_modules").join(&spec.name);
                let Some(manifest) = read_manifest(&package_dir) else {
                    continue;
                };
                if !want.accepts(manifest.version.as_deref()) {
                    seen_versions.extend(manifest.version);
                    continue;
                }
                let version = manifest
                    .version
                    .as_deref()
                    .and_then(|version| semver::Version::parse(version).ok());
                let better = best
                    .as_ref()
                    .is_none_or(|(best_version, _, _)| version > *best_version);
                if better {
                    best = Some((version, package_dir, manifest));
                }
            }
        }
        if let Some((_, package_dir, manifest)) = best {
            return found_package(
                input,
                spec,
                &want,
                package_dir,
                manifest,
                Method::NpxCache,
                rest,
            );
        }
    }

    let cache_text = input
        .npm_cache
        .map(|cache| format!(" or {}", cache.join("_npx").display()))
        .unwrap_or_default();
    let versions_text = if seen_versions.is_empty() {
        String::new()
    } else {
        seen_versions.sort();
        seen_versions.dedup();
        format!(
            " (installed versions that do not match: {})",
            seen_versions.join(", ")
        )
    };
    Err(failure(
        "not_installed",
        format!(
            "no installed {}{requested} under node_modules between {} and its project \
             root{cache_text}{versions_text}; the declared command is kept (resolution never \
             installs or downloads)",
            spec.name,
            input.cwd.display(),
        ),
    ))
}
