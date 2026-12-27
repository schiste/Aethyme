//! Removing the service files.

use super::*;

fn remove_exact(path: &Path, bytes: &[u8], uid: u32) -> io::Result<()> {
    match crate::pr_watch_service_install::existing(path, uid)? {
        Some((current, _)) if current == bytes => std::fs::remove_file(path),
        Some(_) => Err(invalid(
            "a janitor service file changed; refusing to remove it",
        )),
        None => Ok(()),
    }
}

pub(super) fn remove_installed(plan: &Plan, plan_bytes: &[u8]) -> io::Result<()> {
    remove_exact(&plan.unit_path, plan.unit.as_bytes(), plan.uid)?;
    remove_exact(&plan.directory.join(PLAN_FILE), plan_bytes, plan.uid)?;
    match std::fs::remove_file(plan.directory.join(CONTROL_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::File::open(&plan.directory)?.sync_all()
}
