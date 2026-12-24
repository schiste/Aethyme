//! Composing while the archive guard is held.

use super::*;

pub(super) fn compose_inner_under_archive_guard(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    inputs: CompositionInputs<'_>,
    candidate_retainer: Option<&mut CandidateRetainer<'_>>,
    profile: &mut MergeProfile<'_>,
    archive_guard: &crate::collaboration_gc::ArchiveUse,
) -> Result<Composition, ComposeError> {
    if let Some(revisions) = inputs.revision_bindings {
        validate_revision_bindings(request, inputs.deliveries, revisions)?;
    }
    let mut usage = BudgetUsage::default();
    let mut order = Vec::new();
    let unavailable = |detail: String, error: ArchiveError| -> Result<Composition, ComposeError> {
        let unsupported = |reason| CompositionOutcome::Unsupported {
            reason,
            detail: format!("{detail}: {error}"),
        };
        let outcome = match &error {
            ArchiveError::UnsupportedEntry { .. } | ArchiveError::InvalidSnapshot(_) => {
                unsupported(crate::composition::Unsupported::SnapshotEntry)
            }
            ArchiveError::UnsupportedFilter { .. } => {
                unsupported(crate::composition::Unsupported::TransformingAttribute)
            }
            ArchiveError::PartialClone { .. } => {
                unsupported(crate::composition::Unsupported::PartialClone)
            }
            error
                if error.is_incomplete()
                    || matches!(
                        error,
                        ArchiveError::NotACommit { .. } | ArchiveError::UnknownRevision { .. }
                    ) =>
            {
                CompositionOutcome::Refused {
                    reason: Refusal::MissingInput,
                    detail: format!("{detail}: {error}"),
                }
            }
            _ => return Err(error.into()),
        };
        Ok(Composition {
            outcome,
            recipe: None,
            order: Vec::new(),
            usage: BudgetUsage::default(),
        })
    };
    // The baseline is retained like any input, and the candidate's parent
    // is the commit asked for, whichever commit first retained its content.
    let baseline = match collaboration_archive::retain_snapshot_with(
        store,
        repo,
        &request.baseline,
        &mut |_| Ok(()),
    ) {
        Ok(retained) => RetainedSnapshot {
            commit: request.baseline.clone(),
            ..retained
        },
        Err(error) => return unavailable(format!("baseline {}", request.baseline.as_str()), error),
    };
    let mut accepted = Vec::with_capacity(request.accepted.len());
    for commit in &request.accepted {
        if !is_ancestor(repo, commit, &request.baseline)? {
            return Ok(Composition {
                outcome: CompositionOutcome::Refused {
                    reason: Refusal::UnknownBase,
                    detail: format!(
                        "accepted commit {} is not an ancestor of the baseline {}",
                        commit.as_str(),
                        request.baseline.as_str()
                    ),
                },
                recipe: None,
                order: Vec::new(),
                usage: BudgetUsage::default(),
            });
        }
        match collaboration_archive::snapshot_of_commit(repo, commit) {
            Ok(snapshot) => accepted.push(snapshot.id()),
            Err(error) => {
                return unavailable(format!("accepted commit {}", commit.as_str()), error);
            }
        }
    }
    let build_baseline = Baseline {
        retained: baseline,
        accepted,
    };
    let (candidate, plan) = match build(
        BuildInputs {
            store,
            repo,
            request,
            baseline: &build_baseline,
            deliveries: inputs.deliveries,
            seeded_conflict: inputs.seeded_conflict,
        },
        (&mut usage, &mut order),
        profile,
    )? {
        Ok(Built::Candidate(candidate, plan)) => (candidate, plan),
        Ok(Built::Other(outcome)) => {
            return Ok(Composition {
                outcome,
                recipe: None,
                order,
                usage,
            });
        }
        Err(Refused(reason, detail)) => {
            return Ok(Composition {
                outcome: CompositionOutcome::Refused { reason, detail },
                recipe: None,
                order,
                usage,
            });
        }
    };
    let retained =
        collaboration_archive::retain_snapshot_with(store, repo, &candidate.commit, &mut |_| {
            Ok(())
        })?;
    if retained.snapshot_id != candidate.subject {
        return Err(ComposeError::SubjectMismatch {
            commit: candidate.commit.as_str().to_string(),
            expected: candidate.subject.to_string(),
            observed: retained.snapshot_id.to_string(),
        });
    }
    let (bytes, id) = recipe_record(&candidate, &plan, request, inputs, usage, profile)?;
    let object = collaboration_archive::put_object(store, &bytes)?;
    let recipe = RecipeRef { id, object };
    if let Some(retain) = candidate_retainer {
        retain(store, &candidate, &recipe, archive_guard)?;
    }
    Ok(Composition {
        outcome: CompositionOutcome::Candidate(candidate),
        recipe: Some(recipe),
        order,
        usage,
    })
}

pub(super) fn validate_revision_bindings(
    request: &CompositionRequest,
    deliveries: &[String],
    revisions: &BTreeMap<String, RecordId>,
) -> Result<(), ComposeError> {
    let catalog = catalog(request)?;
    let mut unique_revisions = BTreeSet::new();
    for (contribution, revision) in revisions {
        if !catalog.contains_key(contribution.as_str()) {
            return Err(ComposeError::InvalidRequest(format!(
                "revision pin names unknown contribution {contribution}"
            )));
        }
        if !unique_revisions.insert(revision) {
            return Err(ComposeError::InvalidRequest(
                "one immutable revision is pinned to multiple contributions".into(),
            ));
        }
    }
    for contribution in deliveries {
        if !revisions.contains_key(contribution) {
            return Err(ComposeError::InvalidRequest(format!(
                "delivered contribution {contribution} has no immutable revision pin"
            )));
        }
    }
    Ok(())
}
