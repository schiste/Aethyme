//! The repository and directory a service plan belongs to.

use super::*;

pub(super) fn current_repository() -> io::Result<(PathBuf, String)> {
    let cwd = std::env::current_dir()?;
    let repo = crate::GitRepo::discover(&cwd).map_err(io::Error::other)?;
    let repository = repo.main_root().map_err(io::Error::other)?;
    let common = repo.git_common_dir().map_err(io::Error::other)?;
    let uuid = crate::store::repository_identity::read_repository_uuid_marker(&common)
        .map_err(io::Error::other)?
        .ok_or_else(|| invalid("repository has no initialized Aethyme UUID marker"))?;
    Ok((fs::canonicalize(repository)?, uuid))
}

pub(crate) fn service_plan() -> io::Result<Plan> {
    let (repository, uuid) = current_repository()?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for a per-user GC service"))?;
    let home = absolute_directory(&home)?;
    let current = std::env::current_exe()?;
    let runtime = runtime_pair(&current)?;
    Plan::from_runtime(
        &repository,
        &uuid,
        &home,
        // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
        unsafe { libc::geteuid() },
        &runtime,
    )
}

pub(super) fn expected_directory(home: &Path, uuid: &str) -> PathBuf {
    home.join(SERVICE_DIRECTORY).join(uuid)
}
