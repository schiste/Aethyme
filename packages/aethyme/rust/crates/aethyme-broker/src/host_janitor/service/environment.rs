//! The user and home the service runs for.

use super::*;

pub(super) fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    unsafe { libc::geteuid() }
}

pub(super) fn home() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for the per-user janitor service"))?;
    absolute_directory(&home)
}

/// The plan for the running installer-managed runtime.
pub fn current_plan() -> io::Result<Plan> {
    let runtime =
        crate::gc_sweep_service::runtime_pair(&std::env::current_exe()?).map_err(|error| {
            invalid(format!(
                "the host janitor service runs only from an installer-managed release \
             (install one, then `aethyme update`): {error}"
            ))
        })?;
    Plan::from_runtime(&home()?, uid(), &runtime)
}
