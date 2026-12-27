//! Exact private-completion bindings used when a later Local wave builds on
//! an accepted source. This module never makes an unverified synthesis an
//! accepted baseline; it only reconstructs the prior request and provenance
//! bindings that callers must validate before dispatch or gate verification.

use super::{Wave, WaveError, WaveSpec, accepted_completion, id, snapshot};
use crate::collaboration_archive::{self as archive, CommitOid};
use crate::collaboration_state::CollaborationStore;
use crate::composer::{self, CompositionBudget, CompositionRequest};
use crate::composition::CompositionMode;
use crate::local_acceptance::{HistoricalCompletionIdentity, verify_historical_completion};
use crate::local_controller::CompletionSpec;
use crate::local_target::{self, ControllerOwner, TargetRevision};
use crate::resolution::{RequirementRef, ResolutionRequest};
use aethyme_contracts::experimental_v0::{Record, RecordId, SourceSnapshotId};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

mod binding_checks;
mod binding_facts;
mod binding_history;
mod history;
mod history_walk;
mod loading;
mod model;
mod roots;
mod seed_binding;

use history::HistoricalWaveRow;
use history::MAX_HISTORICAL_COMPLETION_DEPTH;
use history::historical_identity;
use history::verify_historical_source;
#[cfg(test)]
pub(crate) use history::verify_historical_source_for_test;
use history_walk::verify_historical_source_inner;
pub(super) use loading::latest_for_admission;
pub(crate) use loading::load;
pub(crate) use loading::load_retained;
pub(crate) use model::Binding;
use model::RevisionRelation;
use roots::classify_revision_relation;
use roots::recipe_json_acceptance_baseline;
use roots::require_completion_root;
#[cfg(test)]
use seed_binding::HistoricalCandidateIdentity;
#[cfg(test)]
use seed_binding::historical_synthesis_candidate_bindings_match;
use seed_binding::verify_historical_seed_binding_git;

#[cfg(test)]
mod tests {
    use super::*;

    fn classified(
        prior_revision: &str,
        current_revision: &str,
        prior_source: &str,
        current_wave_baseline: &str,
        current_revision_baseline: &str,
        prior_selected: &[&str],
        current_selected: &[&str],
    ) -> Result<RevisionRelation, WaveError> {
        classify_revision_relation(
            prior_revision,
            current_revision,
            prior_source,
            current_wave_baseline,
            current_revision_baseline,
            &prior_selected
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
            &current_selected
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn historical_synthesis_binds_seed_result_and_final_candidate_separately() {
        let final_candidate = HistoricalCandidateIdentity {
            subject: "sha256:final-source",
            commit: "final-commit",
            tree: "final-tree",
        };
        let resolver_candidate = HistoricalCandidateIdentity {
            subject: "sha256:seed-source",
            commit: "seed-commit",
            tree: "seed-tree",
        };
        let completion = final_candidate;
        let seed = resolver_candidate;
        assert!(historical_synthesis_candidate_bindings_match(
            final_candidate,
            resolver_candidate,
            completion,
            Some(seed),
        ));

        let tampered_seed = HistoricalCandidateIdentity {
            tree: "tampered-seed-tree",
            ..seed
        };
        assert!(!historical_synthesis_candidate_bindings_match(
            final_candidate,
            resolver_candidate,
            completion,
            Some(tampered_seed),
        ));

        let tampered_final = HistoricalCandidateIdentity {
            tree: "tampered-final-tree",
            ..final_candidate
        };
        assert!(!historical_synthesis_candidate_bindings_match(
            tampered_final,
            resolver_candidate,
            completion,
            Some(seed),
        ));

        assert!(historical_synthesis_candidate_bindings_match(
            final_candidate,
            final_candidate,
            completion,
            None,
        ));
        assert!(!historical_synthesis_candidate_bindings_match(
            final_candidate,
            resolver_candidate,
            completion,
            None,
        ));
    }

    #[test]
    fn same_revision_keeps_cumulative_members_and_source_snapshot_binding() {
        assert_eq!(
            classified(
                "rev-a",
                "rev-a",
                "sha256:source-a",
                "sha256:source-a",
                "sha256:original-a",
                &["delivered-a"],
                &["delivered-a", "new-b"],
            )
            .unwrap(),
            RevisionRelation::Same
        );
        assert!(
            classified(
                "rev-a",
                "rev-a",
                "sha256:source-a",
                "sha256:another-source",
                "sha256:original-a",
                &["delivered-a"],
                &["delivered-a", "new-b"],
            )
            .is_err()
        );
        assert!(
            classified(
                "rev-a",
                "rev-a",
                "sha256:source-a",
                "sha256:source-a",
                "sha256:original-a",
                &["delivered-a"],
                &["new-b"],
            )
            .is_err()
        );
    }

    #[test]
    fn cross_revision_reuses_only_the_exact_pinned_source_snapshot() {
        assert_eq!(
            classified(
                "rev-a",
                "rev-b",
                "sha256:accepted-source",
                "sha256:accepted-source",
                "sha256:accepted-source",
                &["old-id"],
                &["new-id"],
            )
            .unwrap(),
            RevisionRelation::Cross
        );
        assert!(
            classified(
                "rev-a",
                "rev-b",
                "sha256:accepted-source",
                "sha256:other-source",
                "sha256:accepted-source",
                &["old-id"],
                &["new-id"],
            )
            .is_err()
        );
        assert!(
            classified(
                "rev-a",
                "rev-b",
                "sha256:accepted-source",
                "sha256:accepted-source",
                "sha256:other-source",
                &["old-id"],
                &["new-id"],
            )
            .is_err()
        );
    }

    #[test]
    fn duplicate_selection_ids_cannot_become_prior_recipe_members() {
        assert!(
            classified(
                "rev-a",
                "rev-a",
                "sha256:source-a",
                "sha256:source-a",
                "sha256:original-a",
                &["same", "same"],
                &["same", "new"],
            )
            .is_err()
        );
        assert!(
            classified(
                "rev-a",
                "rev-a",
                "sha256:source-a",
                "sha256:source-a",
                "sha256:original-a",
                &["same"],
                &["same", "same"],
            )
            .is_err()
        );
    }
}
