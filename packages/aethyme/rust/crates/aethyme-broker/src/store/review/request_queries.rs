//! Query review requests and refusals.

use super::*;

impl BrokerStore {
    /// Every review request or provider completion for one pull request,
    /// oldest fact first.
    ///
    /// Deliberately unfiltered: spend counts finished reviews and in-flight
    /// counts unfinished ones, so both callers need the whole history and a
    /// convenience filter here would only tempt one of them to use the wrong
    /// one.
    pub fn review_requests_for_pr(
        &self,
        repository: &str,
        pr_number: i64,
    ) -> Result<Vec<ReviewRequest>, BrokerError> {
        let mut statement = self.conn.prepare(&format!(
            "{REVIEW_REQUEST_SELECT} WHERE repository = ?1 AND pr_number = ?2
             ORDER BY COALESCE(requested_at, completed_at, updated_at), id"
        ))?;
        let rows = statement.query_map(params![repository, pr_number], review_request_from_row)?;
        let mut requests = Vec::new();
        for row in rows {
            requests.push(row??);
        }
        Ok(requests)
    }

    /// Every review request or provider completion in one repository, oldest
    /// fact first.
    ///
    /// This is what `review ledger` reads when no pull request is named. The
    /// ledger's whole purpose is answering "why was there no review" long after
    /// the fact, and that question is often asked about a repository rather
    /// than about one pull request somebody already has in mind.
    pub fn review_requests_for_repository(
        &self,
        repository: &str,
    ) -> Result<Vec<ReviewRequest>, BrokerError> {
        let mut statement = self.conn.prepare(&format!(
            "{REVIEW_REQUEST_SELECT} WHERE repository = ?1
             ORDER BY COALESCE(requested_at, completed_at, updated_at), id"
        ))?;
        let rows = statement
            .query_map(params![repository], review_request_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().collect()
    }

    /// The most recent review request or completion of one dimension on one
    /// pull request.
    ///
    /// A reviewer reporting back knows which review it was asked to do, not
    /// which row id carries it, and the unique index means there is one row per
    /// head rather than one row per dimension. Newest wins because a reviewer
    /// that is reporting now was asked most recently; a report about an older
    /// head has to name that head explicitly.
    pub fn latest_review_request(
        &self,
        repository: &str,
        pr_number: i64,
        review_type: &str,
        head_commit: Option<&str>,
    ) -> Result<Option<ReviewRequest>, BrokerError> {
        let (clause, head): (&str, Option<&str>) = match head_commit {
            Some(head) => ("AND head_commit = ?4", Some(head)),
            None => ("AND ?4 IS NULL", None),
        };
        self.conn
            .query_row(
                &format!(
                    "{REVIEW_REQUEST_SELECT}
                      WHERE repository = ?1 AND pr_number = ?2 AND review_type = ?3 {clause}
                      ORDER BY COALESCE(requested_at, completed_at, updated_at) DESC, id DESC LIMIT 1"
                ),
                params![repository, pr_number, review_type, head],
                review_request_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Reviews a provider refused, that nothing has re-asked for since.
    ///
    /// Every repository at once, because `broker status` is per-machine and the
    /// operator asking "why will this gate not clear" does not yet know which
    /// repository to name -- that is the question. The rows are the ledger's
    /// own: review type, pull request, head commit, when it was refused, and a
    /// `detail` that [`crate::ReviewRefusal::parse`] reads back into a
    /// classification plus the provider's words. Nothing new is stored (#173);
    /// what was missing was that the refusal was never written down at all.
    ///
    /// `NOT EXISTS` drops a refusal that a later request for the same
    /// dimension has superseded. A refusal on a head that has since been
    /// re-asked is history, and reporting it would tell an operator to go
    /// looking at a wall that is no longer there.
    ///
    /// `limit` bounds a view that already costs every caller of `broker
    /// status`; the newest refusals are the ones an operator can still act on.
    pub fn review_refusals(&self, limit: usize) -> Result<Vec<ReviewRequest>, BrokerError> {
        let mut statement = self.conn.prepare(&format!(
            "{REVIEW_REQUEST_SELECT}
              WHERE state = 'abandoned'
                AND detail IS NOT NULL
                AND NOT EXISTS (
                  SELECT 1 FROM review_requests newer
                   WHERE newer.repository = review_requests.repository
                     AND newer.pr_number = review_requests.pr_number
                     AND newer.review_type = review_requests.review_type
                     AND (COALESCE(newer.requested_at, newer.completed_at, newer.updated_at)
                              > COALESCE(review_requests.requested_at,
                                         review_requests.completed_at,
                                         review_requests.updated_at)
                          OR (COALESCE(newer.requested_at, newer.completed_at, newer.updated_at)
                                  = COALESCE(review_requests.requested_at,
                                             review_requests.completed_at,
                                             review_requests.updated_at)
                              AND newer.id > review_requests.id))
                )
              ORDER BY updated_at DESC, id DESC
              LIMIT ?1"
        ))?;
        let rows = statement
            .query_map(params![limit as i64], review_request_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let rows = rows.into_iter().collect::<Result<Vec<_>, _>>()?;
        // The classification lives in `detail`, which also carries rule names
        // and debounce windows from every other path that abandons a row.
        // Filtering on what parses keeps this to refusals a provider actually
        // made.
        Ok(rows
            .into_iter()
            .filter(|row| {
                row.detail
                    .as_deref()
                    .is_some_and(|detail| crate::ReviewRefusal::parse(detail).is_some())
            })
            .collect())
    }
}
