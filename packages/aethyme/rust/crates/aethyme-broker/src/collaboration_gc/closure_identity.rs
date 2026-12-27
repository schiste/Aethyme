//! Adding identity proofs and project bindings.

use super::*;

impl<'a> Closure<'a> {
    /// Follow only immutable proof edges selected by roots. Index rows by
    /// themselves do not keep any history alive. This routine never invokes
    /// the identity resolver or takes a second archive lock during GC apply.
    pub(super) fn expand_identity_proofs(&mut self) -> Result<(), GcError> {
        if self.store.schema_version() < 26 {
            return Ok(());
        }
        let mut pending: Vec<RecordId> = self.identity_revision_seeds.iter().cloned().collect();
        let limit = self.identity_revision_limit;
        let object_digests: Vec<ObjectDigest> = self.objects.keys().copied().collect();
        for digest in object_digests {
            let remaining = limit
                .map(|limit| {
                    limit
                        .saturating_sub(self.identity_revision_seeds.len())
                        .saturating_add(1)
                })
                .unwrap_or(usize::MAX);
            if remaining == 0 {
                return Err(GcError::IdentityReplayLimit);
            }
            let mut statement = self.store.read_connection().prepare(
                "SELECT r.revision_record_id FROM contribution_revisions r
                 WHERE r.record_sha256=?1
                   AND NOT EXISTS (
                       SELECT 1 FROM reclaimed_contribution_revisions retired
                       WHERE retired.revision_record_id=r.revision_record_id
                   )
                 ORDER BY r.revision_record_id LIMIT ?2",
            )?;
            let ids: Vec<String> = statement
                .query_map(
                    rusqlite::params![digest.hex(), i64::try_from(remaining).unwrap_or(i64::MAX)],
                    |row| row.get(0),
                )?
                .collect::<Result<_, _>>()?;
            for id in ids {
                let record_id = match RecordId::parse(&id) {
                    Ok(record_id) => record_id,
                    Err(_) => {
                        self.problems
                            .push(format!("rooted revision {id} has a malformed id"));
                        continue;
                    }
                };
                if self.identity_revision_seeds.insert(record_id.clone()) {
                    if limit.is_some_and(|limit| self.identity_revision_seeds.len() > limit) {
                        return Err(GcError::IdentityReplayLimit);
                    }
                    pending.push(record_id);
                }
            }
        }
        while let Some(record_id) = pending.pop() {
            if !self.revisions.insert(record_id.clone()) {
                continue;
            }
            if limit.is_some_and(|limit| self.revisions.len() > limit) {
                return Err(GcError::IdentityReplayLimit);
            }
            let id = record_id.as_str().to_string();
            let row: Option<(String, Option<String>, String, String, String, String)> = self.store.read_connection().query_row(
                "SELECT r.record_sha256,r.brief_object_sha256,r.lineage_record_id,c.record_sha256,c.base_snapshot,c.result_snapshot
                 FROM contribution_revisions r JOIN retained_contributions c ON c.lineage_record_id=r.lineage_record_id
                 WHERE r.revision_record_id=?1
                   AND NOT EXISTS (
                       SELECT 1 FROM reclaimed_contribution_revisions retired
                       WHERE retired.revision_record_id=r.revision_record_id
                   )", [&id],
                |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)),
            ).optional()?;
            let Some((revision, brief, lineage, capture, base, result)) = row else {
                self.problems
                    .push(format!("rooted revision {id} has no retained source proof"));
                continue;
            };
            // Keep the exact ancestor's source without rooting every other
            // revision sharing its capture lineage.
            self.contributions.insert(lineage);
            for digest in std::iter::once(revision)
                .chain(brief)
                .chain(std::iter::once(capture))
            {
                match parse_hex_digest(&digest) {
                    Some(digest) => self.object(digest, RetentionClass::Record),
                    None => self.problems.push(format!(
                        "rooted revision {id} has a malformed object digest"
                    )),
                }
            }
            self.snapshot(&base)?;
            self.snapshot(&result)?;
            let dependencies = {
                let remaining = if limit.is_some() {
                    MAX_IDENTITY_PROOF_EDGES
                        .saturating_sub(self.identity_proof_edges_seen)
                        .saturating_add(1)
                } else {
                    usize::MAX
                };
                let mut statement = self.store.read_connection().prepare(
                    "SELECT base_revision_record_id
                     FROM contribution_revision_identity_bases
                     WHERE revision_record_id=?1
                     ORDER BY base_revision_record_id LIMIT ?2",
                )?;
                let limit_param = i64::try_from(remaining).unwrap_or(i64::MAX);
                statement
                    .query_map(rusqlite::params![id, limit_param], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            if limit.is_some() {
                if self
                    .identity_proof_edges_seen
                    .saturating_add(dependencies.len())
                    > MAX_IDENTITY_PROOF_EDGES
                {
                    return Err(GcError::IdentityReplayLimit);
                }
                self.identity_proof_edges_seen += dependencies.len();
            }
            for dependency in dependencies {
                let dependency_id = match RecordId::parse(&dependency) {
                    Ok(dependency_id) => dependency_id,
                    Err(_) => {
                        self.problems.push(format!(
                            "rooted revision {id} has malformed identity-base reference {dependency}"
                        ));
                        continue;
                    }
                };
                if self.identity_revision_seeds.insert(dependency_id.clone()) {
                    if limit.is_some_and(|limit| self.identity_revision_seeds.len() > limit) {
                        return Err(GcError::IdentityReplayLimit);
                    }
                    pending.push(dependency_id);
                }
            }
        }
        Ok(())
    }

    pub(super) fn approved_project_binding(&mut self) -> Result<(), GcError> {
        if self.store.schema_version() < 26 {
            return Ok(());
        }
        let binding: Option<(String, String, String)> = self
            .store
            .read_connection()
            .query_row(
                "SELECT descriptor_object_sha256,anchor_snapshot,bootstrap_snapshot FROM local_project_bindings
             WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((descriptor, anchor, bootstrap)) = binding {
            match parse_hex_digest(&descriptor) {
                Some(digest) => self.object(digest, RetentionClass::Record),
                None => self
                    .problems
                    .push("approved project descriptor digest is malformed".into()),
            }
            self.snapshot(&anchor)?;
            self.snapshot(&bootstrap)?;
        }
        if self.store.schema_version() >= 31 {
            let associations: Vec<(String, String)> = collect_live_roots(
                self.store
                    .read_connection()
                    .prepare(
                        "SELECT association_record_id,association_object_sha256
                         FROM local_project_associations ORDER BY association_record_id",
                    )?
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?,
                &mut self.identity_roots_remaining,
            )?;
            for (record_id, digest) in associations {
                if RecordId::parse(&record_id).is_err() {
                    self.problems.push(format!(
                        "project association has malformed record id {record_id}"
                    ));
                }
                match parse_hex_digest(&digest) {
                    Some(digest) => self.object(digest, RetentionClass::Record),
                    None => self.problems.push(format!(
                        "project association {record_id} has malformed object digest"
                    )),
                }
            }
        }
        Ok(())
    }
}
