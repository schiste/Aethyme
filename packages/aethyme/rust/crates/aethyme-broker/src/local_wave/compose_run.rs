//! Composing a wave from its source.

use super::*;

/// Compose once and retain the exact immutable source needed for a later
/// failed-check request. Existing Verifying waves load that source from the
/// archive; legacy waves without it remain verifiable but cannot raise a
/// request.
pub(crate) fn compose_with_source(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    repo: &Path,
    wave_id: &RecordId,
) -> Result<ComposedWave, WaveError> {
    let observed = load(store, wave_id)?;
    if observed.phase == WavePhase::Verifying {
        let (wave, source) = load_composition_source(store, owner, repo, wave_id)?;
        return Ok(ComposedWave { wave, source });
    }
    let (wave, request, already_delivered, revision_bindings, namespace_conflict, requirements) = {
        let _archive_guard = archive_use(store)?;
        let response_guard = crate::collaboration_sensitive::response_use(store)?;
        let _authority_guard = target::authorize(store, owner)?;
        let wave = load(store, wave_id)?;
        let state = current(store, owner, &wave)?;
        if wave.phase == WavePhase::Verifying {
            // A concurrent composer completed after the initial observation.
            // Retry through the guarded source loader rather than composing
            // or reconstructing its context here.
            return Err(WaveError::OutcomeUnknown);
        }
        if wave.phase != WavePhase::Frozen {
            return Err(WaveError::OutcomeUnknown);
        }
        let pinned = target::load_revision_under_response(
            store,
            &id(&wave.spec.revision)?,
            &response_guard,
        )?;
        // Validate the complete issuer-selected cohort before composing this
        // scheduling batch. A narrow wave must not hide conflicts with a
        // selected revision that will be admitted in a later wave.
        let namespace_conflict =
            match target::validate_d10_file_namespace(store, &pinned, &pinned.spec.selected) {
                Ok(()) => None,
                Err(TargetError::FileNamespaceConflict(detail)) => Some(detail),
                Err(error) => return Err(error.into()),
            };
        let revision_bindings = pinned
            .revision_bindings
            .as_ref()
            .map(target::D10RevisionBindings::revision_ids)
            .transpose()?;
        let baseline = archive::retained(store, &snapshot(&wave.spec.baseline)?)?
            .ok_or(TargetError::Missing)?;
        let prior = prior_completion::load(store, owner, &wave, &pinned)?;
        let (base_commit, accepted, already_delivered) = if let Some(prior) = prior {
            prior.validate_retained_completion(store)?;
            prior.validate_git_binding(store, repo)?;
            (
                prior.request_baseline_commit().clone(),
                prior.accepted_history(store, &pinned)?,
                Some((prior.key().clone(), prior.previous_members().to_vec())),
            )
        } else {
            (baseline.commit, vec![], None)
        };
        let tx = store
            .connection()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        guard_current(&tx, owner, &wave, state.version)?;
        let changed = tx.execute(
            "UPDATE local_waves SET phase = 'composing' WHERE wave = ?1 AND phase = 'frozen'",
            [wave_id.as_str()],
        )?;
        if changed != 1 {
            return Err(WaveError::Stale);
        }
        if tx.execute("UPDATE local_targets SET phase = 'composing', version = version + 1 WHERE target = ?1 AND active_revision = ?2 AND phase = 'wave_frozen'", params![owner.target(),wave.spec.revision])? != 1 {
            return Err(WaveError::Stale);
        }
        tx.commit()?;
        let request = CompositionRequest {
            baseline: base_commit,
            accepted,
            catalog: pinned.spec.catalog()?,
            deliveries: wave.spec.selected.clone(),
            budget: CompositionBudget {
                max_contributions: wave.spec.policy.max_group,
                ..CompositionBudget::default()
            },
        };
        let requirements: Vec<RequirementRef> = pinned
            .spec
            .requirements
            .iter()
            .map(|id| RequirementRef {
                id: id.clone(),
                path: None,
            })
            .collect();
        (
            wave,
            request,
            already_delivered,
            revision_bindings,
            namespace_conflict,
            requirements,
        )
    };
    let started = std::time::Instant::now();
    let revision_id = id(&wave.spec.revision)?;
    let mut retain_candidate =
        |store: &mut CollaborationStore,
         candidate: &crate::composition::Candidate,
         recipe: &composer::RecipeRef,
         archive_guard: &crate::collaboration_gc::ArchiveUse| {
            #[cfg(test)]
            if crate::collaboration_gc::exclusive_available_for_test(store)
                .map_err(|error| composer::ComposeError::CandidateRetention(error.to_string()))?
            {
                return Err(composer::ComposeError::CandidateRetention(
                    "archive became exclusively available before candidate retention".into(),
                ));
            }
            let response_guard = crate::collaboration_sensitive::response_use(store)
                .map_err(|error| composer::ComposeError::CandidateRetention(error.to_string()))?;
            let authority_guard = target::authorize(store, owner)
                .map_err(|error| composer::ComposeError::CandidateRetention(error.to_string()))?;
            let retention = target::ArtifactRetentionPermit::new(
                store,
                owner,
                archive_guard,
                &response_guard,
                &authority_guard,
            )
            .map_err(|error| composer::ComposeError::CandidateRetention(error.to_string()))?;
            target::retain_artifacts_under_guards(
                store,
                &revision_id,
                std::slice::from_ref(&candidate.subject),
                std::slice::from_ref(&recipe.object),
                &retention,
            )
            .map_err(|error| composer::ComposeError::CandidateRetention(error.to_string()))
        };
    let text_profile_pins = composer::provisional_text_profile_pins();
    let result = if let Some(detail) = namespace_conflict {
        Ok(composer::Composition {
            outcome: crate::composition::CompositionOutcome::Refused {
                reason: crate::composition::Refusal::FileNamespaceConflict,
                detail,
            },
            recipe: None,
            order: Vec::new(),
            usage: composer::BudgetUsage::default(),
        })
    } else {
        match (already_delivered, revision_bindings.as_ref()) {
            (Some((completion, members)), Some(revisions)) => {
                composer::compose_after_accepted_with_candidate_retainer_and_revisions(
                    store,
                    repo,
                    &request,
                    completion,
                    members,
                    revisions,
                    &mut retain_candidate,
                )
            }
            (Some((completion, members)), None) => {
                composer::compose_after_accepted_with_candidate_retainer(
                    store,
                    repo,
                    &request,
                    completion,
                    members,
                    &mut retain_candidate,
                )
            }
            (None, Some(revisions)) => composer::compose_with_candidate_retainer_and_revisions(
                store,
                repo,
                &request,
                revisions,
                &mut retain_candidate,
            ),
            (None, None) => composer::compose_with_candidate_retainer(
                store,
                repo,
                &request,
                &mut retain_candidate,
            ),
        }
    };
    let elapsed = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    // State may have been stopped while the external Git tool ran. Retain the
    // bytes as historical work, but reject changing the current generation.
    let _archive_guard = archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let mut source_data = None;
    let mut resolution_request = None;
    let mut conflict_source = None;
    let mut conflict_retention = None;
    let (mut phase, mut detail, candidate, commit, recipe) = match result {
        Ok(composition) => match &composition.outcome {
            CompositionOutcome::Candidate(candidate) => {
                if let Some(recipe_ref) = composition.recipe.as_ref() {
                    source_data =
                        Some((request.clone(), composition.clone(), requirements.clone()));
                    (
                        "verifying",
                        "trusted verification adapter unavailable".into(),
                        Some(candidate.subject.to_string()),
                        Some(candidate.commit.as_str().to_string()),
                        Some(recipe_ref.object.hex()),
                    )
                } else {
                    (
                        "blocked",
                        "candidate has no recipe".into(),
                        None,
                        None,
                        None,
                    )
                }
            }
            CompositionOutcome::Conflict { .. } => {
                let prepared = (|| {
                    ensure_resolution_supported(store, &composition)?;
                    if wave.spec.prior_completion.is_some() || !request.accepted.is_empty() {
                        return Err(WaveError::ResolutionUnsupported);
                    }
                    let pins = text_profile_pins.as_ref().map_err(|error| {
                        WaveError::Invalid(format!("conflict profile pin capture failed: {error}"))
                    })?;
                    let plan = write_conflict_plan_record(
                        store,
                        &wave,
                        &request,
                        &composition,
                        &requirements,
                        revision_bindings.as_ref(),
                        pins,
                    )?;
                    let request_record = resolution::request_resolution(
                        store,
                        repo,
                        &request,
                        &composition,
                        &[],
                        &requirements,
                        None,
                    )?;
                    let source =
                        write_conflict_source_record(store, &wave, request_record.record(), &plan)?;
                    let mut prospective = wave.clone();
                    prospective.phase = WavePhase::Blocked;
                    prospective.resolution_request = Some(request_record.record().clone());
                    prospective.composition_source = Some(source.clone());
                    validate_conflict_request_binding_records(
                        store,
                        repo,
                        request_record.record(),
                        &source,
                        Some(&prospective),
                    )?;
                    let revision = id(&wave.spec.revision)?;
                    let retention = prepare_conflict_request_retention(
                        store,
                        owner,
                        ConflictRequestRetentionInput {
                            revision: &revision,
                            request: &request_record,
                            composition_request: &request,
                            plan: &plan,
                            source: &source,
                        },
                        RetentionGuards {
                            archive: &_archive_guard,
                            response: &_response_guard,
                            authority: &authority_guard,
                        },
                    )?;
                    Ok((request_record, source, retention))
                })();
                match prepared {
                    Ok((request_record, source, retention)) => {
                        resolution_request = Some(request_record.record().clone());
                        conflict_source = Some(source);
                        conflict_retention = Some(retention);
                        (
                            "blocked",
                            composition.outcome.code().into(),
                            None,
                            None,
                            None,
                        )
                    }
                    Err(error) => (
                        "blocked",
                        format!("composer conflict; frozen request binding failed: {error}"),
                        None,
                        None,
                        None,
                    ),
                }
            }
            outcome => {
                let phase = if matches!(outcome, CompositionOutcome::Unsupported { .. }) {
                    "unsupported"
                } else if matches!(outcome, CompositionOutcome::NoChange { .. }) {
                    "no_change"
                } else {
                    "blocked"
                };
                (phase, outcome.code().to_string(), None, None, None)
            }
        },
        Err(error) => ("outcome_unknown", error.to_string(), None, None, None),
    };
    let mut source = None;
    let mut composition_source = conflict_source;
    if let Some((request, composition, requirements)) = source_data {
        match write_source_record(store, &wave, &request, &composition, &requirements) {
            Ok(reference) => {
                let retained_source = CompositionSource {
                    record: reference.clone(),
                    request,
                    composition,
                    requirements,
                };
                let validate = (|| {
                    let mut source_wave = wave.clone();
                    source_wave.phase = WavePhase::Verifying;
                    source_wave.candidate_snapshot = retained_source
                        .composition
                        .outcome
                        .candidate()
                        .map(|candidate| candidate.subject.clone());
                    source_wave.candidate_commit = retained_source
                        .composition
                        .outcome
                        .candidate()
                        .map(|candidate| candidate.commit.clone());
                    source_wave.recipe_object = retained_source
                        .composition
                        .recipe
                        .as_ref()
                        .map(|recipe| recipe.object);
                    source_wave.composition_source = Some(reference.clone());
                    let revision = id(&wave.spec.revision)?;
                    let pinned =
                        target::load_revision_under_response(store, &revision, &_response_guard)?;
                    let payload = source_payload(
                        &source_wave,
                        &retained_source.request,
                        &retained_source.composition,
                        &retained_source.requirements,
                    )?;
                    validate_source_context(
                        store,
                        repo,
                        owner,
                        &source_wave,
                        &pinned,
                        &payload,
                        &retained_source,
                    )?;
                    retain_composition_source(
                        store,
                        owner,
                        &revision,
                        &reference,
                        &retained_source,
                        &pinned,
                        RetentionGuards {
                            archive: &_archive_guard,
                            response: &_response_guard,
                            authority: &authority_guard,
                        },
                    )
                })();
                match validate {
                    Ok(()) => {
                        composition_source = Some(reference);
                        source = Some(retained_source);
                    }
                    Err(error) => {
                        phase = "blocked";
                        detail = format!("candidate composition source retention failed: {error}");
                    }
                }
            }
            Err(error) => {
                phase = "blocked";
                detail = format!("candidate composition source persistence failed: {error}");
            }
        }
    }
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state: (String, Option<String>) = tx.query_row(
        "SELECT phase,active_revision FROM local_targets WHERE target=?1",
        [owner.target()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if state.0 != "composing" || state.1.as_deref() != Some(wave.spec.revision.as_str()) {
        return Err(WaveError::Stale);
    }
    if let Some(retention) = conflict_retention {
        if retention.revision.as_str() != wave.spec.revision {
            return Err(WaveError::Stale);
        }
        let released: bool = tx.query_row(
            "SELECT released FROM local_target_revisions WHERE revision=?1",
            [retention.revision.as_str()],
            |row| row.get(0),
        )?;
        if released {
            return Err(WaveError::Stale);
        }
        for snapshot in &retention.snapshots {
            tx.execute(
                "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'snapshot', ?2)",
                params![retention.revision.as_str(), snapshot.as_str()],
            )?;
        }
        for contribution in &retention.contributions {
            tx.execute(
                "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'contribution', ?2)",
                params![retention.revision.as_str(), contribution.as_str()],
            )?;
        }
        for object in &retention.objects {
            tx.execute(
                "INSERT OR IGNORE INTO local_target_roots VALUES (?1, 'object', ?2)",
                params![retention.revision.as_str(), object.hex()],
            )?;
        }
    }
    if tx.execute("UPDATE local_waves SET phase=?2, detail=?3, candidate_snapshot=?4, candidate_commit=?5, recipe_object=?6, composition_ms=?7, resolution_request_record_id=?8, resolution_request_object=?9, composition_source_record_id=?10, composition_source_object=?11 WHERE wave=?1 AND phase='composing'", params![wave_id.as_str(),phase,detail,candidate,commit,recipe,elapsed,resolution_request.as_ref().map(|record| record.id.as_str()),resolution_request.as_ref().map(|record| record.object.hex()),composition_source.as_ref().map(|record| record.id.as_str()),composition_source.as_ref().map(|record| record.object.hex())])? != 1 {
        return Err(WaveError::Stale);
    }
    let next = if phase == "verifying" {
        "waiting_for_input"
    } else if phase == "outcome_unknown" {
        "outcome_unknown"
    } else {
        "idle"
    };
    tx.execute("UPDATE local_targets SET phase=?3, resume_phase=?4, version=version+1 WHERE target=?1 AND active_revision=?2 AND phase='composing'", params![owner.target(),wave.spec.revision,next,if phase == "verifying" { Some("verifying") } else { None }])?;
    if !matches!(phase, "verifying" | "outcome_unknown") {
        for contribution in &wave.spec.selected {
            tx.execute("UPDATE local_target_dispositions SET status=?3, detail=?4 WHERE revision=?1 AND contribution=?2 AND status='in_wave'", params![wave.spec.revision,contribution,if phase == "unsupported" { "unsupported" } else { "blocked" },detail])?;
        }
    }
    tx.commit()?;
    let wave = load(store, wave_id)?;
    Ok(ComposedWave { wave, source })
}
