//! Adding a contribution to the closure.

use super::*;

impl<'a> Closure<'a> {
    pub(super) fn contribution(&mut self, lineage: &str) -> Result<(), GcError> {
        if !self.contributions.insert(lineage.to_string()) {
            return Ok(());
        }
        let row: Option<(String, String, String)> = self
            .store
            .read_connection()
            .query_row(
                "SELECT record_sha256, base_snapshot, result_snapshot
                 FROM retained_contributions WHERE lineage_record_id = ?1",
                [lineage],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((record, base, result)) = row else {
            self.problems
                .push(format!("contribution {lineage} is not indexed"));
            return Ok(());
        };
        match parse_hex_digest(&record) {
            Some(digest) => self.object(digest, RetentionClass::Record),
            None => self
                .problems
                .push(format!("contribution {lineage} has a malformed record")),
        }
        // The decision brief attached to it (#661) is part of it: kept
        // while it is, reclaimed with it. A superseded brief is named by
        // nothing and goes as an orphan.
        let brief: Option<String> = self
            .store
            .read_connection()
            .query_row(
                "SELECT brief_sha256 FROM contribution_briefs WHERE lineage_record_id = ?1",
                [lineage],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(brief) = brief {
            match parse_hex_digest(&brief) {
                Some(digest) => self.object(digest, RetentionClass::Record),
                None => self.problems.push(format!(
                    "contribution {lineage} has a malformed brief digest"
                )),
            }
        }
        // Immutable rationale revisions are retained by the same live capture,
        // target or reader root as their source lineage. Index rows alone are
        // not roots: the old closure uses these edges too when reclaiming it.
        if self.store.schema_version() >= 26 {
            let base = "SELECT r.revision_record_id,r.record_sha256,r.brief_object_sha256
                        FROM contribution_revisions r
                        WHERE r.lineage_record_id=?1
                          AND NOT EXISTS (
                              SELECT 1 FROM reclaimed_contribution_revisions retired
                              WHERE retired.revision_record_id=r.revision_record_id
                          )
                        ORDER BY r.revision_record_id";
            let sql = match self.identity_revision_limit {
                Some(limit) => format!("{base} LIMIT {}", limit.saturating_add(1)),
                None => base.to_string(),
            };
            let revisions: Vec<(String, String, Option<String>)> = self
                .store
                .read_connection()
                .prepare(&sql)?
                .query_map([lineage], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?;
            for (record_text, revision, brief) in revisions {
                let record_id = match RecordId::parse(&record_text) {
                    Ok(record_id) => record_id,
                    Err(_) => {
                        self.problems.push(format!(
                            "contribution {lineage} has a malformed immutable revision id"
                        ));
                        continue;
                    }
                };
                let inserted = self.identity_revision_seeds.insert(record_id);
                if inserted
                    && self
                        .identity_revision_limit
                        .is_some_and(|limit| self.identity_revision_seeds.len() > limit)
                {
                    return Err(GcError::IdentityReplayLimit);
                }
                for digest in std::iter::once(revision).chain(brief) {
                    match parse_hex_digest(&digest) {
                        Some(digest) => self.object(digest, RetentionClass::Record),
                        None => self.problems.push(format!(
                            "contribution {lineage} has a malformed immutable revision object digest"
                        )),
                    }
                }
            }
        }
        self.snapshot(&base)?;
        self.snapshot(&result)
    }
}
