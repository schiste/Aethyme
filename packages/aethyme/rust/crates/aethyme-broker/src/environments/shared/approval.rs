//! Approval of a shared environment's next revision.

use super::{file_at_ref, io};
use crate::broker::gate_trust::environment::ApprovalRefusal;
use crate::environments::compile::{CompileContext, EnvironmentOwner, compile, select_components};
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::spec::HostEnvironmentsFile;
use crate::environments::ENVIRONMENTS_FILE;
use std::path::Path;

/// The note that stops the supervisor repeating one refusal.
const NOT_APPROVED: &str = "redeploy not approved";

impl Lifecycle {
    /// Before a redeploy exports, builds or stops anything.
    pub(super) fn require_revision_approval(
        &self,
        main_root: &Path,
        repository: &str,
        name: &str,
        sha: &str,
        host: &HostEnvironmentsFile,
    ) -> Result<(), LifecycleError> {
        let file = file_at_ref(main_root, sha)
            .map_err(io)?
            .ok_or_else(|| io(format!("{sha} has no {ENVIRONMENTS_FILE}")))?;
        let spec = Self::shared_spec(&file, name)?;
        let context = CompileContext {
            repository: repository.to_string(),
            owner: EnvironmentOwner::Ref {
                name: name.to_string(),
            },
            worktree_fingerprint: String::new(),
            source_commit: Some(sha.to_string()),
            source_dirty: false,
            source_digest: String::new(),
        };
        let mut snapshot =
            compile(&file, host, &spec.profile, ENVIRONMENTS_FILE, &context).map_err(io)?;
        select_components(&mut snapshot, &Default::default());
        let owner = Some(&snapshot.owner);
        Ok(self.require_approval(owner, Some(main_root), main_root, &snapshot.components)?)
    }

    /// The line the supervisor prints for a refused redeploy, the first time
    /// only. `None` once the same refusal is on the environment's history.
    pub(super) fn unapproved_once(
        &mut self,
        env_id: &str,
        name: &str,
        refusal: &ApprovalRefusal,
    ) -> Option<String> {
        let line = format!(
            "redeploy of {name} skipped: {}: {}",
            refusal.code, refusal.message
        );
        let reported = self.store.transitions(env_id, 200).is_ok_and(|history| {
            history
                .iter()
                .find(|transition| transition.reason == NOT_APPROVED)
                .and_then(|transition| transition.detail.as_ref())
                .is_some_and(|detail| detail["message"] == refusal.message.as_str())
        });
        if reported {
            return None;
        }
        crate::warn_unrecorded(
            "record a refused redeploy",
            self.store.note(
                env_id,
                NOT_APPROVED,
                &self.actor,
                Some(&serde_json::json!({ "code": refusal.code, "message": refusal.message })),
            ),
        );
        Some(line)
    }
}
