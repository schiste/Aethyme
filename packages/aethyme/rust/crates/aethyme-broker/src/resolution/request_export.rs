//! The exported view of a request.

use super::*;

impl ResolutionRequest {
    pub fn preference(&self) -> Option<&Preference> {
        self.preference.as_ref()
    }

    /// The decision's allowance when this request was loaded.
    pub fn allowance(&self) -> Allowance {
        self.allowance
    }

    /// Versioned, bounded metadata view for export. The matching input
    /// manifest is emitted separately and carries no content bytes.
    pub fn export_json(
        &self,
        status: &ResolutionAttemptStatus,
        manifest: &ResolutionInputManifest,
    ) -> Result<serde_json::Value, ResolutionError> {
        if self.record() != &status.request
            || status.request_sha256 != status.request.object.hex()
            || status.input_sha256 != resolution_input_digest(self, &status.request.object)
            || manifest.sha256 != status.input_manifest_sha256
        {
            return Err(invalid("resolution export packet binding mismatch"));
        }
        validate_manifest_scope(self, manifest)?;
        let encoded_manifest = encode_input_manifest(
            &status.request.object,
            status.limits,
            &manifest.entries,
            usize::try_from(status.limits.max_manifest_bytes)
                .map_err(|_| invalid("stored manifest byte limit"))?,
        )?;
        if ObjectDigest::of(&encoded_manifest).hex() != manifest.sha256 {
            return Err(invalid("resolution export manifest digest mismatch"));
        }
        let member_json = |member: &GroupMember| {
            serde_json::json!({
                "id": member.id,
                "lineage_record_id": member.lineage.as_str(),
                "base_snapshot": member.base.as_str(),
                "result_snapshot": member.result.as_str(),
                "base_commit": member.base_commit.as_str(),
                "result_commit": member.result_commit.as_str(),
            })
        };
        let snapshot_json = |snapshot: &RetainedSnapshot| {
            serde_json::json!({
                "snapshot": snapshot.snapshot_id.as_str(),
                "record_id": snapshot.record_id.as_str(),
                "commit": snapshot.commit.as_str(),
                "entry_count": snapshot.entry_count,
                "content_bytes": snapshot.content_bytes,
            })
        };
        let trigger = match &self.trigger {
            Trigger::Conflict(conflicts) => serde_json::json!({
                "kind": "conflict",
                "conflicts": conflicts.iter().map(|conflict| serde_json::json!({
                    "path": conflict.path,
                    "input_commit": conflict.input.as_str(),
                    "reason": conflict.reason,
                })).collect::<Vec<_>>(),
            }),
            Trigger::FailedChecks { candidate, checks } => serde_json::json!({
                "kind": "failed_checks",
                "candidate": candidate.as_str(),
                "checks": checks.iter().map(|check| serde_json::json!({"check": check.check})).collect::<Vec<_>>(),
            }),
        };
        Ok(serde_json::json!({
            "schema": "aethyme.resolution-attempt-packet/experimental-v0",
            "attempt": status.to_json(),
            "request": {
                "record_id": self.record().id.as_str(),
                "object_sha256": self.record().object.hex(),
                "decision_key": self.decision_key(),
                "trigger": trigger,
                "baseline": snapshot_json(&self.baseline),
                "accumulator": snapshot_json(&self.accumulator),
                "decision_members": self.decision_members.iter().map(member_json).collect::<Vec<_>>(),
                "members": self.members.iter().map(member_json).collect::<Vec<_>>(),
                "contents": self.contents.iter().map(member_json).collect::<Vec<_>>(),
                "requirements": self.requirements.iter().map(|requirement| serde_json::json!({
                    "id": requirement.id,
                    "path": requirement.path,
                })).collect::<Vec<_>>(),
                "scope": self.scope,
                "protected": self.protected(),
                "preference": self.preference.as_ref().map(|preference| serde_json::json!({
                    "authorized_by": preference.authorized_by,
                    "prefer": preference.prefer,
                })),
                "allowance": {
                    "limit": self.allowance.limit,
                    "used": self.allowance.used,
                    "remaining": self.allowance.remaining(),
                },
            },
            "input_manifest": {
                "sha256": manifest.sha256,
                "entries": manifest.entries.iter().map(|entry| serde_json::json!({
                    "snapshot": entry.snapshot.as_str(),
                    "path": entry.path,
                    "kind": entry.kind.map(entry_kind_name),
                    "bytes": entry.bytes,
                    "sha256": entry.sha256,
                })).collect::<Vec<_>>(),
            },
            "authority": {
                "session_label": "provenance_only",
                "dispatch": "not_authorized_by_this_packet",
                "acceptance": "not_authorized_by_this_packet",
            },
        }))
    }
}
