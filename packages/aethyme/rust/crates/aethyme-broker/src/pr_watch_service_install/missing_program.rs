//! Whether an installed service still has a program to run.

use super::*;

/// The program this repository's installed service names, when it is gone.
/// `None` without an installed, verifiable service.
pub(crate) fn missing_program(home: &Path, uuid: &str) -> Option<PathBuf> {
    let manifest = home
        .join("Library/Application Support/Aethyme/watch-services")
        .join(uuid)
        .join("plan.json");
    if !manifest.exists() {
        return None;
    }
    let (plan, _, _) = lifecycle::load(home, uuid).ok()?;
    (!plan.broker.exists()).then_some(plan.broker)
}
