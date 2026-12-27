//! Removing claims that are no longer needed.

use super::*;

impl Core {
    /// Remove claims that name no currently published counter: those of
    /// forgotten worktrees, and those a slow command made for a counter
    /// that was already superseded. The claim for a published counter is
    /// never removed, so this can never hide a claim [`Core::flush`] needs.
    pub(crate) fn sweep_claims(&self, directory: &Path) {
        let Ok(entries) = fs::read_dir(directory.join(CLAIMS)) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let key = name.split('.').next().unwrap_or_default();
            let current = self
                .watching
                .get(key)
                .and_then(|watched| watched.published)
                .map(|published| claim_name(key, &format!("{}:{published}", self.epoch)));
            if current.as_deref() != Some(name.as_str()) {
                hint(fs::remove_file(entry.path()));
            }
        }
    }
}
