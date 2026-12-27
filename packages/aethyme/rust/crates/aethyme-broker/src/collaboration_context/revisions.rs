//! Explicit immutable revision selection, sharing L3 ranking and budgets.
//!
//! This profile does not scan a mutable "latest" index. The caller names the
//! exact revisions that may be considered. An answer is advisory and is not
//! inserted into the legacy lineage cache.

use super::*;
use crate::collaboration_identity_store::{
    ContributionRevisionPin, IdentityStoreError, ResolvedContributionRevision,
    resolve_approved_project_binding_with_archive_use,
    resolve_bound_contribution_revisions_with_archive_use,
};
use aethyme_contracts::experimental_v0::ContributionId;

mod brief;
mod encode;
mod retrieve;

pub(super) use brief::attach_bound_brief;
use encode::encode_context;
pub use retrieve::retrieve_revisions;

pub const REVISION_CONTEXT_PROFILE: &str = "aethyme.context.exact-revisions/experimental-v0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionPin {
    pub contribution_id: ContributionId,
    pub revision_record_id: RecordId,
    pub object_digest: ObjectDigest,
}

#[derive(Debug, thiserror::Error)]
pub enum RevisionContextError {
    #[error(transparent)]
    Context(#[from] ContextError),
    #[error(transparent)]
    Identity(#[from] IdentityStoreError),
    #[error("the same immutable revision was selected with incompatible pins")]
    ConflictingPin,
    #[error("a selected immutable revision is unavailable to this reader")]
    RevisionUnavailable,
    #[error("reader visibility changed while exact revision context was read")]
    VisibilityChanged,
}

impl RevisionContextError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Context(error) => error.code(),
            Self::Identity(error) => error.code(),
            Self::ConflictingPin => "conflicting_revision_pin",
            Self::RevisionUnavailable => "revision_unavailable",
            Self::VisibilityChanged => "visibility_changed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_cli::project_test_support::BoundProjectFixture;
    use crate::collaboration_identity_store::{
        ContributionRevisionRequest, resolve_bound_contribution_revision,
        revise_contribution_for_operation,
    };
    use aethyme_contracts::experimental_v0::brief::Decision;

    fn brief(reason: &str) -> Brief {
        Brief {
            intent: "Keep the public interface stable".into(),
            decisions: vec![Decision {
                scope_ref: "a.txt".into(),
                choice: "preserve the source transition".into(),
                reason: reason.into(),
            }],
            ..Brief::default()
        }
    }

    fn pin(revision: &ResolvedContributionRevision) -> RevisionPin {
        RevisionPin {
            contribution_id: revision.revision().contribution_id().clone(),
            revision_record_id: revision.record_id().clone(),
            object_digest: revision.object_digest(),
        }
    }

    fn revise(
        fixture: &mut BoundProjectFixture,
        operation: &crate::collaboration_capture::OperationId,
        rationale: &Brief,
    ) -> ResolvedContributionRevision {
        revise_contribution_for_operation(
            &mut fixture.store,
            &fixture.binding,
            ContributionRevisionRequest {
                operation_id: operation,
                file_operations: None,
                brief: Some(rationale),
                depends_on: None,
            },
        )
        .unwrap()
    }

    fn first_revision(fixture: &mut BoundProjectFixture) -> ResolvedContributionRevision {
        let base = fixture.bootstrap_commit.clone();
        let result = fixture.commit_file("a.txt", b"first revision\n").unwrap();
        let receipt = fixture
            .capture_operation("context-first", &base, &result)
            .unwrap();
        revise(fixture, &receipt.operation_id, &brief("original rationale"))
    }

    fn query(revision: &ResolvedContributionRevision) -> ContextQuery {
        ContextQuery {
            scope: vec![b"a.txt".to_vec()],
            source: Some(revision.revision().base().clone()),
            analysis: Vec::new(),
            budget: Budget::default(),
        }
    }

    #[test]
    fn an_unresolved_profile_is_a_gap_and_its_paths_do_not_rank_revisions() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let revision = first_revision(&mut fixture);
        let view_options = crate::analysis_view::ViewOptions::new(
            crate::analysis_view::ViewProfile::current("fixture"),
        );
        let view = crate::analysis_view::view_for_snapshot(
            &fixture.store,
            revision.revision().base(),
            &view_options,
        )
        .unwrap();
        let mut analysis = view.find_references("a", 64).unwrap();
        analysis.provenance = None;
        analysis.result = Some(super::super::object(vec![(
            "callers",
            super::super::Value::Array(vec![super::super::text("a.txt")]),
        )]));

        let mut request = query(&revision);
        request.analysis.push(analysis);
        let result =
            retrieve_revisions(&fixture.store, &request, &[pin(&revision)], &LocalProject).unwrap();

        assert!(
            result
                .selection
                .gaps
                .iter()
                .any(|gap| gap == "analysis_unavailable")
        );
        assert!(result.selection.items.iter().all(|item| {
            item.reasons
                .iter()
                .all(|reason| reason.kind != ReasonKind::ImpactEdge)
        }));
    }

    #[test]
    fn exact_context_keeps_old_rationale_after_new_revision_and_legacy_attach() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let old = first_revision(&mut fixture);
        let old_pin = pin(&old);
        let request = query(&old);
        let before = retrieve_revisions(
            &fixture.store,
            &request,
            std::slice::from_ref(&old_pin),
            &LocalProject,
        )
        .unwrap();
        assert_eq!(before.selection.items.len(), 1);
        let updated = brief("new rationale with the same source bytes");
        let new_brief =
            attach_brief(&mut fixture.store, old.capture_record_id(), &updated).unwrap();
        assert_ne!(
            Some(new_brief.clone()),
            old.revision().brief().map(|r| r.record_id.clone())
        );
        let head: String = fixture.store.read_connection().query_row(
            "SELECT revision_record_id FROM contribution_revision_heads WHERE contribution_id=?1",
            [old.revision().contribution_id().as_str()], |row| row.get(0),
        ).unwrap();
        assert_ne!(head, old.record_id().as_str());
        let old_again =
            retrieve_revisions(&fixture.store, &request, &[old_pin], &LocalProject).unwrap();
        assert_eq!(before.record, old_again.record);
        assert_eq!(before.cache_key, old_again.cache_key);
        assert!(
            String::from_utf8(old_again.record)
                .unwrap()
                .contains("original rationale")
        );
        let alias: String = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT brief_record_id FROM contribution_briefs WHERE lineage_record_id=?1",
                [old.capture_record_id().as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(alias, new_brief.as_str());
        let operation =
            crate::collaboration_capture::OperationId::parse(old.capture_operation_id().unwrap())
                .unwrap();
        let historical_retry = revise(&mut fixture, &operation, old.brief().unwrap());
        assert_eq!(historical_retry.record_id(), old.record_id());
        let head_after_retry: String = fixture.store.read_connection().query_row(
            "SELECT revision_record_id FROM contribution_revision_heads WHERE contribution_id=?1",
            [old.revision().contribution_id().as_str()], |row| row.get(0),
        ).unwrap();
        assert_eq!(
            head_after_retry, head,
            "retrying X after Y must not rewind the head"
        );
        let alias_after_retry: String = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT brief_record_id FROM contribution_briefs WHERE lineage_record_id=?1",
                [old.capture_record_id().as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(alias_after_retry, new_brief.as_str());
        let digest: String = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT record_sha256 FROM contribution_revisions WHERE revision_record_id=?1",
                [&head],
                |row| row.get(0),
            )
            .unwrap();
        let new_pin = RevisionPin {
            contribution_id: old.revision().contribution_id().clone(),
            revision_record_id: RecordId::parse(&head).unwrap(),
            object_digest: hex_digest(&digest).unwrap(),
        };
        let newest =
            retrieve_revisions(&fixture.store, &request, &[new_pin], &LocalProject).unwrap();
        assert_ne!(newest.cache_key, before.cache_key);
        assert!(
            String::from_utf8(newest.record)
                .unwrap()
                .contains("new rationale with the same source bytes")
        );
    }

    #[test]
    fn exact_context_zero_brief_budget_and_permuted_pins_are_deterministic() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let old = first_revision(&mut fixture);
        let operation =
            crate::collaboration_capture::OperationId::parse(old.capture_operation_id().unwrap())
                .unwrap();
        let new = revise(
            &mut fixture,
            &operation,
            &brief("second immutable rationale"),
        );
        let mut request = query(&old);
        request.budget.max_brief_tokens = 0;
        let forward = retrieve_revisions(
            &fixture.store,
            &request,
            &[pin(&old), pin(&new)],
            &LocalProject,
        )
        .unwrap();
        let reverse = retrieve_revisions(
            &fixture.store,
            &request,
            &[pin(&new), pin(&old)],
            &LocalProject,
        )
        .unwrap();
        assert_eq!(forward.record, reverse.record);
        assert_eq!(forward.selection.items.len(), 2);
        assert_eq!(forward.selection.brief_tokens, 0);
        assert!(
            forward
                .selection
                .items
                .iter()
                .all(|item| item.brief_included == Some(false))
        );
        let record = String::from_utf8(forward.record).unwrap();
        assert!(!record.contains("original rationale"));
        assert!(!record.contains("second immutable rationale"));
    }

    #[test]
    fn exact_context_refuses_conflicting_pin_and_changed_visibility_epoch() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let revision = first_revision(&mut fixture);
        let mut forged = pin(&revision);
        forged.object_digest = ObjectDigest::from_bytes([0; 32]);
        assert!(matches!(
            retrieve_revisions(
                &fixture.store,
                &query(&revision),
                &[pin(&revision), forged],
                &LocalProject
            ),
            Err(RevisionContextError::ConflictingPin)
        ));
        struct ChangingEpoch(std::cell::Cell<u64>);
        impl Visibility for ChangingEpoch {
            fn name(&self) -> &str {
                "changing-reader"
            }
            fn epoch(&self) -> u64 {
                let epoch = self.0.get();
                self.0.set(epoch + 1);
                epoch
            }
            fn visible(&self, _: &str) -> bool {
                true
            }
        }
        assert!(matches!(
            retrieve_revisions(
                &fixture.store,
                &query(&revision),
                &[pin(&revision)],
                &ChangingEpoch(std::cell::Cell::new(0))
            ),
            Err(RevisionContextError::VisibilityChanged)
        ));
    }

    #[test]
    fn exact_context_hidden_and_absent_revisions_have_the_same_public_refusal() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let revision = first_revision(&mut fixture);
        struct Hidden;
        impl Visibility for Hidden {
            fn name(&self) -> &str {
                "hidden-reader"
            }
            fn epoch(&self) -> u64 {
                0
            }
            fn visible(&self, _: &str) -> bool {
                false
            }
        }
        let hidden = retrieve_revisions(
            &fixture.store,
            &query(&revision),
            &[pin(&revision)],
            &Hidden,
        )
        .unwrap_err();
        let mut absent = pin(&revision);
        absent.revision_record_id = RecordId::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
        let unknown =
            retrieve_revisions(&fixture.store, &query(&revision), &[absent], &Hidden).unwrap_err();
        assert!(matches!(hidden, RevisionContextError::RevisionUnavailable));
        assert!(matches!(unknown, RevisionContextError::RevisionUnavailable));
        assert_eq!(hidden.code(), unknown.code());
        assert_eq!(hidden.to_string(), unknown.to_string());
    }

    #[test]
    fn exact_context_dependency_gaps_follow_selected_items_and_byte_budget() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let prerequisite = first_revision(&mut fixture);
        let operation = crate::collaboration_capture::OperationId::parse(
            prerequisite.capture_operation_id().unwrap(),
        )
        .unwrap();
        let selected_a = revise(
            &mut fixture,
            &operation,
            &brief("later independent rationale"),
        );
        // Capture B from the exact prior result, so only B changes. It cannot
        // match an A query through paths or a Brief's scope references.
        let result_a =
            crate::collaboration_archive::pin_commit(fixture.repo_path(), "HEAD").unwrap();
        let result_b = fixture.commit_file("b.txt", b"unrelated path\n").unwrap();
        let receipt = fixture
            .capture_operation("context-dependent", &result_a, &result_b)
            .unwrap();
        let dependencies = [prerequisite.record_id().clone()];
        let dependent = revise_contribution_for_operation(
            &mut fixture.store,
            &fixture.binding,
            ContributionRevisionRequest {
                operation_id: &receipt.operation_id,
                file_operations: None,
                brief: None,
                depends_on: Some(&dependencies),
            },
        )
        .unwrap();
        let request = query(&selected_a);
        let unrelated = retrieve_revisions(
            &fixture.store,
            &request,
            &[pin(&selected_a), pin(&dependent)],
            &LocalProject,
        )
        .unwrap();
        assert_eq!(unrelated.selection.items.len(), 1);
        assert!(
            !unrelated
                .selection
                .gaps
                .iter()
                .any(|gap| gap.starts_with("missing_prerequisite:")
                    || gap.starts_with("prerequisite_not_returned:"))
        );
        let mut request_b = query(&dependent);
        request_b.scope = vec![b"b.txt".to_vec()];
        let selected = retrieve_revisions(
            &fixture.store,
            &request_b,
            &[pin(&dependent)],
            &LocalProject,
        )
        .unwrap();
        assert!(selected.selection.gaps.contains(&format!(
            "missing_prerequisite:{}",
            prerequisite.record_id()
        )));
        assert!(selected.selection.gaps.contains(&format!(
            "prerequisite_not_returned:{}",
            prerequisite.record_id()
        )));
        // Exercise the encoder's byte-budget retry directly with the already
        // resolver-validated revision and selection from the actual store.
        let query_value = object(vec![("scope", Value::Array(vec![path_value(b"b.txt")]))]);
        let mut empty_selection = selected.selection.clone();
        empty_selection.items.clear();
        empty_selection.brief_tokens = 0;
        empty_selection.truncated_by.insert("bytes");
        let empty = encode_context(
            &request_b,
            &LocalProject,
            &query_value,
            "bounded",
            std::slice::from_ref(&dependent),
            empty_selection,
        )
        .unwrap();
        request_b.budget.max_bytes = empty.record.len();
        let bounded = encode_context(
            &request_b,
            &LocalProject,
            &query_value,
            "bounded",
            &[dependent],
            selected.selection,
        )
        .unwrap();
        assert!(bounded.selection.items.is_empty());
        assert!(
            !bounded
                .selection
                .gaps
                .iter()
                .any(|gap| gap.starts_with("missing_prerequisite:")
                    || gap.starts_with("prerequisite_not_returned:"))
        );
        assert_eq!(bounded.record, empty.record);
    }

    fn release_captures(store: &mut CollaborationStore) {
        let operations: Vec<String> = store.read_connection().prepare(
            "SELECT operation_id FROM retention_roots WHERE kind='contribution' AND released_ms IS NULL"
        ).unwrap().query_map([], |row| row.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
        for operation in operations {
            assert!(crate::collaboration_gc::release_retention(store, &operation).unwrap());
        }
        let active: i64 = store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM retention_roots WHERE released_ms IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            active, 0,
            "proof retention must not be masked by capture roots"
        );
    }

    fn age_own_archive(store: &CollaborationStore) {
        let before_grace =
            std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 60 * 60);
        for directory in std::fs::read_dir(store.project_dir().join("objects/sha256")).unwrap() {
            for file in std::fs::read_dir(directory.unwrap().path()).unwrap() {
                let path = file.unwrap().path();
                assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
                std::fs::File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(before_grace))
                    .unwrap();
            }
        }
    }

    fn collect(store: &mut CollaborationStore) -> crate::collaboration_gc::GcReport {
        let options = crate::collaboration_gc::GcOptions::default();
        let plan = crate::collaboration_gc::plan(store, &options).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        crate::collaboration_gc::apply(store, &plan.digest, &options).unwrap()
    }

    #[test]
    fn exact_pin_reads_unrooted_history_during_grace_without_creating_retention() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let first = first_revision(&mut fixture);
        let first_result_commit =
            crate::collaboration_archive::pin_commit(fixture.repo.path(), "HEAD").unwrap();
        let second_commit = fixture
            .commit_file("a.txt", b"unrooted descendant source transition\n")
            .unwrap();
        let receipt = fixture
            .capture_operation(
                "context-grace-descendant",
                &first_result_commit,
                &second_commit,
            )
            .unwrap();
        let second = revise(
            &mut fixture,
            &receipt.operation_id,
            &brief("rationale retained only by the archive grace period"),
        );
        release_captures(&mut fixture.store);
        let root_counts = |store: &CollaborationStore| -> (i64, i64, i64) {
            store.read_connection().query_row(
                "SELECT (SELECT count(*) FROM object_pins), (SELECT count(*) FROM reader_leases), (SELECT count(*) FROM retention_roots WHERE released_ms IS NULL)",
                [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).unwrap()
        };
        let before = root_counts(&fixture.store);
        assert_eq!(before.2, 0);
        let retrieved = retrieve_revisions(
            &fixture.store,
            &query(&second),
            &[pin(&second)],
            &LocalProject,
        )
        .expect("an exact pin seeds its retained proof closure during grace");
        assert_eq!(retrieved.selection.items.len(), 1);
        assert!(
            String::from_utf8(retrieved.record)
                .unwrap()
                .contains("rationale retained only by the archive grace period")
        );
        assert_eq!(
            root_counts(&fixture.store),
            before,
            "a read must not grant durable retention"
        );
        age_own_archive(&fixture.store);
        collect(&mut fixture.store);
        assert!(
            !crate::collaboration_archive::object_path(&fixture.store, &first.object_digest())
                .exists()
        );
        assert!(
            retrieve_revisions(
                &fixture.store,
                &query(&second),
                &[pin(&second)],
                &LocalProject
            )
            .is_err(),
            "retired proof must remain unavailable"
        );
    }

    #[test]
    fn exact_revision_pin_keeps_ancestor_proofs_then_gc_reclaims_unrooted_history() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        let first = first_revision(&mut fixture);
        let first_result_commit =
            crate::collaboration_archive::pin_commit(fixture.repo.path(), "HEAD").unwrap();
        let second_commit = fixture
            .commit_file("a.txt", b"second source transition\n")
            .unwrap();
        let receipt = fixture
            .capture_operation("context-second", &first_result_commit, &second_commit)
            .unwrap();
        let second = revise(
            &mut fixture,
            &receipt.operation_id,
            &brief("descendant rationale"),
        );
        let dependency: i64 = fixture.store.read_connection().query_row(
            "SELECT count(*) FROM contribution_revision_identity_bases WHERE revision_record_id=?1 AND base_revision_record_id=?2",
            [second.record_id().as_str(), first.record_id().as_str()], |row| row.get(0),
        ).unwrap();
        assert_eq!(dependency, 1);
        let root = crate::collaboration_gc::pin_object(
            &mut fixture.store,
            crate::collaboration_gc::PinClass::CitedEvidence,
            &second.object_digest(),
            "exact-proof-root",
            None,
        )
        .unwrap();
        release_captures(&mut fixture.store);
        age_own_archive(&fixture.store);
        collect(&mut fixture.store);
        for digest in [
            first.object_digest(),
            first.brief_object_digest().unwrap(),
            second.object_digest(),
            second.brief_object_digest().unwrap(),
        ] {
            assert!(
                crate::collaboration_archive::object_path(&fixture.store, &digest).is_file(),
                "live exact proof {}",
                digest.hex()
            );
        }
        resolve_bound_contribution_revision(
            &fixture.store,
            &fixture.binding,
            second.record_id(),
            second.object_digest(),
            second.revision().contribution_id(),
        )
        .unwrap();
        assert!(crate::collaboration_gc::release_pin(&mut fixture.store, root).unwrap());
        age_own_archive(&fixture.store);
        let report = collect(&mut fixture.store);
        assert!(!report.reclaimed.is_empty());
        for digest in [
            first.object_digest(),
            first.brief_object_digest().unwrap(),
            second.object_digest(),
            second.brief_object_digest().unwrap(),
        ] {
            assert!(
                !crate::collaboration_archive::object_path(&fixture.store, &digest).exists(),
                "unrooted history {} must be reclaimed",
                digest.hex()
            );
        }
        assert!(
            crate::collaboration_archive::object_path(
                &fixture.store,
                &fixture.binding.descriptor_object()
            )
            .is_file()
        );
        assert!(
            crate::collaboration_archive::object_path(
                &fixture.store,
                &ObjectDigest::of_snapshot(&fixture.bootstrap_snapshot)
            )
            .is_file()
        );
        let binding =
            crate::collaboration_identity_store::resolve_approved_project_binding(&fixture.store)
                .unwrap()
                .unwrap();
        assert_eq!(
            binding.descriptor_record_id(),
            fixture.binding.descriptor_record_id()
        );
        assert!(
            resolve_bound_contribution_revision(
                &fixture.store,
                &binding,
                second.record_id(),
                second.object_digest(),
                second.revision().contribution_id()
            )
            .is_err()
        );
        // A new operation may capture the identical source lineage after GC.
        // It must not revive old immutable records or their retired Brief alias.
        let bootstrap = fixture.bootstrap_commit.clone();
        let recaptured = fixture
            .capture_operation("context-recapture", &bootstrap, &first_result_commit)
            .unwrap();
        assert_eq!(&recaptured.contribution, first.capture_record_id());
        let fresh = revise(
            &mut fixture,
            &recaptured.operation_id,
            &brief("new logical operation after reclamation"),
        );
        assert_ne!(
            fresh.revision().contribution_id(),
            first.revision().contribution_id()
        );
        assert_ne!(fresh.record_id(), first.record_id());
        let plan = crate::collaboration_gc::plan(
            &mut fixture.store,
            &crate::collaboration_gc::GcOptions::default(),
        )
        .unwrap();
        assert!(
            plan.blockers.is_empty(),
            "retired roots must not reappear: {:?}",
            plan.blockers
        );
        resolve_bound_contribution_revision(
            &fixture.store,
            &fixture.binding,
            fresh.record_id(),
            fresh.object_digest(),
            fresh.revision().contribution_id(),
        )
        .unwrap();
    }
}
