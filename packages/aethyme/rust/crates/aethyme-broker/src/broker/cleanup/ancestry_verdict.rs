//! Provenance judged from ancestry.

use super::*;

impl Broker {
    pub(in super::super) fn cleanup_provenance_from_ancestry(
        &self,
        session: &Session,
        session_head: &str,
        delivery_targets: &[String],
    ) -> Result<(CleanupProvenance, String), BrokerOpError> {
        let released_queue_entry_id = if session.accepted_queue_entry_id.is_none() {
            self.store.released_checkpoint_queue_entry(session.id)?
        } else {
            None
        };
        let accepted_queue_entry_id = session.accepted_queue_entry_id.or(released_queue_entry_id);
        let mut provenance = CleanupProvenance {
            representation: CleanupRepresentation::Unproven,
            session_head: session_head.into(),
            adopted_head: session.adopted_head.clone(),
            accepted_session_head: session.accepted_session_head.clone(),
            accepted_integration_commit: session.accepted_integration_commit.clone(),
            accepted_integration_tree: session.accepted_integration_tree.clone(),
            accepted_queue_entry_id,
            accepted_queue_status: None,
            represented_on: None,
            represented_by_commit: None,
            pending_commit_count: 0,
        };

        let Some(accepted_head) = session.accepted_session_head.as_deref() else {
            let adopted_head = session
                .adopted_head
                .as_deref()
                .or(session.adoption_base.as_deref())
                .or(session.diff_base.as_deref());
            if adopted_head == Some(session_head) {
                let represented_on = delivery_targets
                    .iter()
                    .find(|target| self.repo.is_ancestor(session_head, target))
                    .cloned();
                if let Some(represented_on) = represented_on {
                    provenance.representation = CleanupRepresentation::Represented;
                    provenance.represented_on = Some(represented_on.clone());
                    return Ok((
                        provenance,
                        format!(
                            "unchanged adoption boundary is represented on delivery target {}",
                            short_commit(&represented_on)
                        ),
                    ));
                }
                return Ok((
                    provenance,
                    "unchanged adoption boundary is not represented on any delivery target".into(),
                ));
            }
            if let Some(adopted_head) = adopted_head
                && self.repo.is_ancestor(adopted_head, session_head)
            {
                let pending = self.repo.commit_count_between(adopted_head, session_head)?;
                provenance.representation = CleanupRepresentation::Pending;
                provenance.pending_commit_count = pending;
                return Ok((
                    provenance,
                    format!(
                        "{pending} session commit(s) after the adoption boundary have never been accepted"
                    ),
                ));
            }
            return Ok((
                provenance,
                "session HEAD cannot be related safely to its recorded adoption boundary".into(),
            ));
        };

        if accepted_head != session_head {
            if self.repo.is_ancestor(accepted_head, session_head) {
                let pending = self
                    .repo
                    .commit_count_between(accepted_head, session_head)?;
                provenance.representation = CleanupRepresentation::Pending;
                provenance.pending_commit_count = pending;
                return Ok((
                    provenance,
                    format!(
                        "{pending} session commit(s) remain after the last accepted checkpoint"
                    ),
                ));
            }
            return Ok((
                provenance,
                "session HEAD rewrites or diverges from the last accepted checkpoint".into(),
            ));
        }

        let (Some(queue_entry_id), Some(integration_commit), Some(integration_tree)) = (
            accepted_queue_entry_id,
            session.accepted_integration_commit.as_deref(),
            session.accepted_integration_tree.as_deref(),
        ) else {
            return Ok((
                provenance,
                "accepted checkpoint is missing queue, integration commit, or integration tree provenance"
                    .into(),
            ));
        };
        let entry = self.store.merge_queue_entry_if_exists(queue_entry_id)?;
        let Some(entry) = entry else {
            if released_queue_entry_id == Some(queue_entry_id)
                && self.repo.commit_tree_id(integration_commit).ok().as_deref()
                    == Some(integration_tree)
            {
                let represented_on = delivery_targets
                    .iter()
                    .find(|target| self.repo.is_ancestor(integration_commit, target))
                    .cloned();
                if let Some(represented_on) = represented_on {
                    provenance.representation = CleanupRepresentation::Represented;
                    provenance.represented_on = Some(represented_on.clone());
                    return Ok((
                        provenance,
                        format!(
                            "accepted queue entry {queue_entry_id} was GC-released after its checkpoint pin; integration commit is represented on {represented_on}"
                        ),
                    ));
                }
            }
            return Ok((
                provenance,
                format!("accepted queue entry {queue_entry_id} is missing"),
            ));
        };
        provenance.accepted_queue_status = Some(entry.status);
        if entry.session_id != session.id
            || entry.head_commit != accepted_head
            || !matches!(
                entry.status,
                MergeStatus::Promoted | MergeStatus::ExternallyLanded | MergeStatus::Superseded
            )
        {
            return Ok((
                provenance,
                format!(
                    "accepted queue entry {queue_entry_id} does not prove this session checkpoint"
                ),
            ));
        }
        if self.repo.commit_tree_id(integration_commit).ok().as_deref() != Some(integration_tree) {
            return Ok((
                provenance,
                "accepted integration commit and tree provenance do not match".into(),
            ));
        }
        let represented_on = delivery_targets
            .iter()
            .find(|target| self.repo.is_ancestor(integration_commit, target))
            .cloned();
        let Some(represented_on) = represented_on else {
            return Ok((
                provenance,
                "accepted integration commit is not represented on local main, integration, or configured upstream"
                    .into(),
            ));
        };
        provenance.representation = CleanupRepresentation::Represented;
        provenance.represented_on = Some(represented_on.clone());
        Ok((
            provenance,
            format!(
                "accepted checkpoint is represented on delivery target {}",
                short_commit(&represented_on)
            ),
        ))
    }
}
