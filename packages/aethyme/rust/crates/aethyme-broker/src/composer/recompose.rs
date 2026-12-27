//! Recomposing without some contributions.

use super::*;

/// Recompose `subtraction.from` without `subtraction.remove` from its
/// retained constituents, plus `subtraction.keep`. `request.deliveries` is
/// ignored. Refuses with `inseparable_selection` when `from` records no
/// constituents, a constituent is no longer retained, or a kept
/// contribution builds on `from` itself.
pub fn recompose_without(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    subtraction: &Subtraction,
) -> Result<Composition, ComposeError> {
    recompose_inner(
        store,
        repo,
        request,
        subtraction,
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        },
    )
}

pub fn recompose_structural_without(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    subtraction: &Subtraction,
    engine: &MergirafEngine,
) -> Result<StructuralComposition, ComposeError> {
    let mut profile = MergeProfile {
        engine: Some(engine),
        observations: Vec::new(),
        text_merges: 0,
        accepted_baseline: None,
    };
    let composition = recompose_inner(store, repo, request, subtraction, &mut profile)?;
    Ok(StructuralComposition {
        composition,
        observations: profile.observations,
    })
}

fn recompose_inner(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    subtraction: &Subtraction,
    profile: &mut MergeProfile<'_>,
) -> Result<Composition, ComposeError> {
    let catalog = catalog(request)?;
    let refuse = |detail: String| {
        Ok(Composition {
            outcome: CompositionOutcome::Refused {
                reason: Refusal::InseparableSelection,
                detail,
            },
            recipe: None,
            order: Vec::new(),
            usage: BudgetUsage::default(),
        })
    };
    let Some(from) = catalog.get(subtraction.from.as_str()) else {
        return refuse(format!("{} is not a known contribution", subtraction.from));
    };
    if from.derived_from.is_empty() {
        return refuse(format!(
            "{} records no constituents to recompose from",
            from.id
        ));
    }
    for removed in &subtraction.remove {
        if !from.derived_from.contains(removed) {
            return refuse(format!("{removed} is not a constituent of {}", from.id));
        }
    }
    for kept in &subtraction.keep {
        if subtraction.remove.contains(kept) || *kept == from.id {
            // Keeping what is removed, or X itself, would rebuild X.
            return refuse(format!("{kept} is both kept and removed from {}", from.id));
        }
    }
    let originals: Vec<String> = from
        .derived_from
        .iter()
        .filter(|id| !subtraction.remove.contains(id))
        .cloned()
        .collect();
    for id in &originals {
        let Some(spec) = catalog.get(id.as_str()) else {
            return refuse(format!("constituent {id} is not a known contribution"));
        };
        if retained_of(store, spec)?.is_none() {
            return refuse(format!(
                "constituent {id} is no longer retained, so {} cannot be recomposed without {}",
                from.id,
                subtraction.remove.join(", ")
            ));
        }
    }
    let from_result = retained_of(store, from)?.map(|retained| retained.result.snapshot_id);
    for kept in &subtraction.keep {
        if depends_on(&catalog, kept, &from.id) {
            return refuse(format!(
                "{kept} requires {}, which the selection removes",
                from.id
            ));
        }
        if let (Some(spec), Some(from_result)) = (catalog.get(kept.as_str()), &from_result)
            && let Some(retained) = retained_of(store, spec)?
            && retained.base.snapshot_id == *from_result
        {
            return refuse(format!("{kept} was built on {}", from.id));
        }
    }
    let mut deliveries = originals.clone();
    deliveries.extend(subtraction.keep.iter().cloned());
    compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &deliveries,
            recomposition: Some(subtraction),
            revision_bindings: None,
            seeded_conflict: None,
        },
        None,
        profile,
    )
}

/// The archive's entry for `spec`, if it has a lineage and it is retained.
pub(super) fn retained_of(
    store: &CollaborationStore,
    spec: &ContributionSpec,
) -> Result<Option<RetainedContribution>, ArchiveError> {
    match &spec.lineage {
        Some(lineage) => collaboration_archive::retained_contribution(store, lineage),
        None => Ok(None),
    }
}
