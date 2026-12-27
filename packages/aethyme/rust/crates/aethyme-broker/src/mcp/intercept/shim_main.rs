use super::*;

/// The multi-call entry point; call it first in `main`. `None`: this is not
/// a shim invocation and `main` continues. Otherwise the process exit code
/// (only reached when no `exec` replaced the process).
pub fn shim_main() -> Option<u8> {
    let mut args = std::env::args_os();
    let argv0 = args.next()?;
    let name = shim_name(&argv0)?.to_string();
    let launcher = LAUNCHERS.contains(&name.as_str());
    let started = Instant::now();
    let host = super::super::host_directory();
    let compiled = host.as_ref().map(
        |directory| match std::fs::read(directory.join(MATCH_FILE)) {
            Ok(bytes) => parse_match_file(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err("match_file_absent"),
            Err(_) => Err("match_file_unreadable"),
        },
    );
    let is_shim = launcher || matches!(&compiled, Some(Ok(file)) if file.shims_executable(&name));
    if !is_shim {
        return None;
    }
    let rest: Vec<OsString> = args.collect();
    // SAFETY: isatty only inspects file descriptor 0.
    let interactive = unsafe { libc::isatty(0) } == 1;
    Some(run_shim(&ShimCall {
        name,
        argv0,
        rest,
        compiled,
        host,
        path_env: std::env::var_os("PATH"),
        self_exe: std::env::current_exe()
            .ok()
            .and_then(|path| path.canonicalize().ok()),
        guard: guard_active(
            std::env::var_os(GUARD_ENV).as_deref(),
            std::env::var_os(DEPTH_ENV).as_deref(),
        ),
        depth: count(std::env::var_os(DEPTH_ENV).as_deref()),
        hops: chain_hops(std::env::var_os(HOPS_ENV).as_deref(), std::process::id()),
        interactive,
        started,
    }))
}

pub(super) fn count(value: Option<&OsStr>) -> u32 {
    value
        .and_then(OsStr::to_str)
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}
