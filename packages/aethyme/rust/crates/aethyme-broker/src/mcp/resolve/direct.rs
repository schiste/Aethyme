use super::*;

pub(super) struct Found {
    pub(super) finalized: Finalized,
    pub(super) method: Method,
    pub(super) package: Option<PackageInfo>,
}

pub(super) fn resolve_direct(input: &ResolveInput<'_>) -> Result<Found, Failure> {
    let program = &input.argv[0];
    let path = if program.contains('/') {
        let path = PathBuf::from(program);
        if path.is_absolute() {
            path
        } else {
            input.cwd.join(path)
        }
    } else {
        search_path(program, input.path_env).ok_or_else(|| {
            failure(
                "program_not_found",
                format!("{program} is not on the caller's PATH"),
            )
        })?
    };
    Ok(Found {
        finalized: finalize(&path, &input.argv[1..], input.path_env)?,
        method: Method::Direct,
        package: None,
    })
}

pub(super) fn resolve_bin(
    input: &ResolveInput<'_>,
    bin: &str,
    rest: &[String],
) -> Result<Found, Failure> {
    let script = find_bin(input.cwd, bin).ok_or_else(|| {
        failure(
            "not_installed",
            format!(
                "no node_modules/.bin/{bin} between {} and its project root; the declared \
                 command is kept (resolution never installs or downloads)",
                input.cwd.display()
            ),
        )
    })?;
    Ok(Found {
        finalized: finalize(&script, rest, input.path_env)?,
        method: Method::NodeModulesBin,
        package: None,
    })
}

pub(super) fn find_bin(cwd: &Path, bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        return None;
    }
    project_directories(cwd)
        .into_iter()
        .map(|dir| dir.join("node_modules").join(".bin").join(bin))
        .find(|candidate| candidate.is_file())
}
