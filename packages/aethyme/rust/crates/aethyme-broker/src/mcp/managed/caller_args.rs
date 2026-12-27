use super::*;

/// Whether a top-level argv names a package spec `apply_caller` can replace.
pub fn replaceable_spec(argv: &[String]) -> bool {
    launcher_start(argv)
        .and_then(|(_, start)| scan_launcher(argv, start))
        .is_some_and(|scanned| scanned.packages.is_empty() && scanned.positional < argv.len())
}

/// The caller's arguments without options the base arguments already hold.
pub fn without_base_options(caller_args: &[String], base_args: &[String]) -> Vec<String> {
    caller_args
        .iter()
        .filter(|arg| !(arg.starts_with('-') && base_args.contains(arg)))
        .cloned()
        .collect()
}

/// An entry argv with the caller's arguments (and package spec) applied:
/// `caller_package` replaces the launcher's package spec (refused when the
/// argv has none at its top level), and `caller_args` are appended, behind
/// a `--` for `npm exec` when the argv has none.
pub fn apply_caller(
    argv: &[String],
    caller_args: &[String],
    caller_package: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut out = argv.to_vec();
    let layout = launcher_start(argv)
        .and_then(|(launcher, start)| scan_launcher(argv, start).map(|scan| (launcher, scan)));
    if let Some(package) = caller_package {
        match &layout {
            Some((_, scanned)) if scanned.packages.is_empty() && scanned.positional < out.len() => {
                out[scanned.positional] = package.to_string();
            }
            _ => {
                return Err(
                    "the entry's argv names no package spec to replace with the caller's version"
                        .into(),
                );
            }
        }
    }
    if let Some(("npm exec", scanned)) = &layout
        && !caller_args.is_empty()
        && !scanned.separated
        && !out[scanned.positional.min(out.len())..]
            .iter()
            .any(|word| word == "--")
    {
        out.push("--".into());
    }
    out.extend(caller_args.iter().cloned());
    Ok(out)
}
