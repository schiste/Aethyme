//! The digest of the plan's authorized content.

use super::*;

impl GcPlan {
    pub fn finish_digest(&mut self) -> Result<(), serde_json::Error> {
        #[derive(serde::Serialize)]
        struct Authorization<'a> {
            schema_version: u32,
            #[serde(skip_serializing_if = "Option::is_none")]
            age_anchor_ms: Option<i64>,
            policy: &'a RetentionPolicy,
            rows: &'a [GcRowCandidate],
            files: Vec<AuthorizedFile<'a>>,
            worktrees: &'a [GcWorktreeCandidate],
            artifacts: &'a [GcArtifactCandidate],
            orphans: &'a [GcOrphanCandidate],
            // Omitted when empty, like the budget below, so a plan with no
            // gate cache candidates keeps the digest it had before gate
            // caches were inventoried.
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            gate_caches: &'a [GcGateCacheCandidate],
            // Omitted when empty for the same reason as gate caches.
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            recovery_archives: &'a [GcRecoveryArchiveCandidate],
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            environment_caches: &'a [GcEnvironmentCacheCandidate],
            blockers: &'a [GcBlocker],
            checkpoint_pin_releases: &'a [GcCheckpointPinRelease],
            publication_exposure_expiries: &'a [GcPublicationExposureExpiry],
        }
        let bytes = serde_json::to_vec(&Authorization {
            schema_version: self.schema_version,
            age_anchor_ms: self.age_anchor_ms,
            policy: &self.policy,
            rows: &self.rows,
            files: self.files.iter().map(AuthorizedFile::from).collect(),
            worktrees: &self.worktrees,
            artifacts: &self.artifacts,
            orphans: &self.orphans,
            gate_caches: &self.gate_caches,
            recovery_archives: &self.recovery_archives,
            environment_caches: &self.environment_caches,
            blockers: &self.blockers,
            checkpoint_pin_releases: &self.checkpoint_pin_releases,
            publication_exposure_expiries: &self.publication_exposure_expiries,
        })?;
        let bytes = if self.gate_caches.is_empty() {
            without_gate_cache_budget(bytes, self.policy.gate_cache_bytes_budget)
        } else {
            bytes
        };
        self.digest = format!("{:x}", Sha256::digest(bytes));
        Ok(())
    }
}

/// What a plan digest binds for one file candidate.
///
/// A gate log is deleted only while it still has the reviewed hash, so the
/// digest binds the whole candidate. The command metrics log is append-only,
/// and its rewrite is reviewed as "drop rows older than the cutoff": the
/// cutoff is bound by `age_anchor_ms` and `policy.command_metrics_days`, and
/// the hashes and sizes the plan saw are reporting only. Binding them would
/// make every plan unconfirmable, because each command appends a row.
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum AuthorizedFile<'a> {
    Exact(&'a GcFileCandidate),
    MetricsTrim {
        path: &'a str,
        action: GcFileAction,
        trim: &'static str,
    },
}

impl<'a> From<&'a GcFileCandidate> for AuthorizedFile<'a> {
    fn from(candidate: &'a GcFileCandidate) -> Self {
        if candidate.action == GcFileAction::Rewrite && candidate.path == COMMAND_METRICS_LOG {
            Self::MetricsTrim {
                path: &candidate.path,
                action: candidate.action,
                trim: "rows_older_than_age_cutoff",
            }
        } else {
            Self::Exact(candidate)
        }
    }
}

/// The authorization bytes with `policy.gate_cache_bytes_budget` taken out.
///
/// The budget decides only which gate cache entries are candidates. With none,
/// it authorizes nothing, and leaving it in would change the digest of every
/// plan -- including one reviewed with a binary that predates the field --
/// for a setting that removes nothing. It is the last field of
/// [`RetentionPolicy`] and `rows` follows `policy`, so the serialized form is
/// exactly `,"gate_cache_bytes_budget":N},"rows":`; the struct order is fixed
/// at compile time and a test pins it.
pub(super) fn without_gate_cache_budget(bytes: Vec<u8>, budget: u64) -> Vec<u8> {
    let needle = format!(r#","gate_cache_bytes_budget":{budget}}},"rows":"#);
    let text = String::from_utf8(bytes).expect("serde_json writes UTF-8");
    text.replacen(&needle, r#"},"rows":"#, 1).into_bytes()
}

pub(super) fn is_zero_count(count: &usize) -> bool {
    *count == 0
}
