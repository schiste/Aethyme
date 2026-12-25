//! Writing the service files.

use super::*;

/// Publish exactly the plan's files (no replacement, no activation).
pub fn install_files(plan: &Plan) -> io::Result<Vec<PathBuf>> {
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    crate::pr_watch_service_install::install_exact_files(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &[(PLAN_FILE, bytes.as_slice())],
        plan.unit.as_bytes(),
    )
}
