//! Walking the completion history and verifying each step.

use super::*;

pub(super) fn verify_historical_source_inner(
    store: &CollaborationStore,
    response: &crate::collaboration_sensitive::ResponseUse,
    key: &RecordId,
    completion: &CompletionSpec,
    wave_spec: &WaveSpec,
    seen: &mut BTreeSet<String>,
    depth: usize,
) -> Result<(), WaveError> {
    if depth >= MAX_HISTORICAL_COMPLETION_DEPTH || !seen.insert(key.to_string()) {
        return Err(WaveError::Invalid(
            "historical completion source chain is cyclic or too deep".into(),
        ));
    }
    let result = (|| {
        let row = store.read_connection().query_row(
            "SELECT body,phase,detail,sequence,target,revision,candidate_snapshot,
                    candidate_commit,recipe_object,composition_source_record_id,
                    composition_source_object,resolution_request_record_id,
                    resolution_request_object,resolution_result_record_id,
                    resolution_result_object
             FROM local_waves WHERE wave=?1",
            [&completion.wave],
            |row| {
                Ok(HistoricalWaveRow {
                    body: row.get(0)?,
                    phase: row.get(1)?,
                    detail: row.get(2)?,
                    sequence: row.get(3)?,
                    target: row.get(4)?,
                    revision: row.get(5)?,
                    candidate_snapshot: row.get(6)?,
                    candidate_commit: row.get(7)?,
                    recipe_object: row.get(8)?,
                    composition_source_record_id: row.get(9)?,
                    composition_source_object: row.get(10)?,
                    resolution_request_record_id: row.get(11)?,
                    resolution_request_object: row.get(12)?,
                    resolution_result_record_id: row.get(13)?,
                    resolution_result_object: row.get(14)?,
                })
            },
        )?;
        let record = Record::decode(&row.body, &[&super::super::SCHEMA])
            .map_err(|error| WaveError::Invalid(format!("historical wave record: {error}")))?;
        let body: Value = serde_json::from_slice(&row.body)?;
        let stored_spec: WaveSpec = serde_json::from_value(body["spec"].clone())?;
        if record.id().as_str() != completion.wave
            || record.canonical_bytes() != row.body
            || row.phase != "accepted"
            || row.detail.as_deref() != Some(key.as_str())
            || row.sequence != wave_spec.sequence
            || row.target != completion.target
            || row.revision != completion.revision
            || stored_spec != *wave_spec
            || row.candidate_snapshot.as_deref() != Some(completion.source.as_str())
            || row.candidate_commit.as_deref() != Some(completion.candidate_commit.as_str())
        {
            return Err(WaveError::Invalid(
                "historical accepted wave source projection".into(),
            ));
        }
        let source_ref = super::super::record_ref(
            row.composition_source_record_id.as_deref(),
            row.composition_source_object.as_deref(),
        )?
        .ok_or_else(|| WaveError::Invalid("accepted wave has no composition source".into()))?;
        let request_ref = super::super::record_ref(
            row.resolution_request_record_id.as_deref(),
            row.resolution_request_object.as_deref(),
        )?;
        let result_ref = super::super::record_ref(
            row.resolution_result_record_id.as_deref(),
            row.resolution_result_object.as_deref(),
        )?;
        let historical_synthesis = match (request_ref.as_ref(), result_ref.as_ref()) {
            (None, None) => None,
            (Some(request), Some(result)) => {
                let proof = crate::resolution::read_retained_synthesized_result_for_refs(
                    store, request, result,
                )?;
                if proof.status.state != crate::resolution::ResolutionAttemptState::Settled
                    || proof.status.outcome.as_deref() != Some("synthesized")
                    || proof.status.response_sha256.is_none()
                    || proof.status.request != *request
                    || proof.status.request_sha256 != request.object.hex()
                    || proof.status.result.as_ref() != Some(result)
                    || proof.status.input_manifest_sha256 != proof.input_manifest.sha256
                    || proof.request.baseline().snapshot_id.as_str() != wave_spec.baseline
                    || proof.group_record != *result
                {
                    return Err(WaveError::Invalid(
                        "historical synthesized baseline or result differs from its wave".into(),
                    ));
                }
                for reference in [request.object.hex(), result.object.hex()] {
                    require_completion_root(store, key, "object", &reference)?;
                }
                require_completion_root(store, key, "object", &proof.input_manifest.sha256)?;
                require_completion_root(store, key, "snapshot", proof.candidate_subject.as_str())?;
                for digest in proof
                    .input_manifest
                    .entries
                    .iter()
                    .filter_map(|entry| entry.sha256.as_deref())
                {
                    require_completion_root(store, key, "object", digest)?;
                }
                Some(proof)
            }
            _ => {
                return Err(WaveError::Invalid(
                    "historical wave has an incomplete synthesized request/result pair".into(),
                ));
            }
        };

        let recipe_object = row
            .recipe_object
            .as_deref()
            .map(super::super::object)
            .transpose()?
            .ok_or_else(|| {
                WaveError::Invalid("accepted wave has no composition recipe object".into())
            })?;
        let source_bytes = archive::read_object_bounded(
            store,
            &source_ref.object,
            super::super::COMPOSITION_SOURCE_MAX_BYTES,
        )?;
        let source_record =
            Record::decode(&source_bytes, &[&super::super::COMPOSITION_SOURCE_SCHEMA]).map_err(
                |error| WaveError::Invalid(format!("composition source record: {error}")),
            )?;
        if source_record.id() != source_ref.id || source_record.canonical_bytes() != source_bytes {
            return Err(WaveError::Invalid(
                "historical composition source digest".into(),
            ));
        }
        let payload: super::super::CompositionSourcePayload =
            serde_json::from_slice(&source_bytes)?;
        let source = super::super::source_from_payload(&payload, &source_ref)?;
        let candidate = source
            .composition
            .outcome
            .candidate()
            .ok_or_else(|| WaveError::Invalid("historical source has no candidate".into()))?;
        let recipe = source
            .composition
            .recipe
            .as_ref()
            .ok_or_else(|| WaveError::Invalid("historical source has no recipe".into()))?;
        if payload.wave != completion.wave
            || payload.revision != completion.revision
            || payload.profile != composer::PROVISIONAL_TEXT_PROFILE
            || source.record != source_ref
            || recipe.object != recipe_object
            || candidate.baseline_source != composer::COMPOSER_BASELINE_SOURCE
            || candidate.baseline != source.request.baseline
        {
            return Err(WaveError::Invalid(
                "historical composition source candidate binding".into(),
            ));
        }

        let revision_id = super::super::id(&completion.revision)?;
        let revision =
            local_target::load_revision_history_under_response(store, &revision_id, response)?;
        if revision.target != completion.target
            || revision.issuer != wave_spec.issuer
            || wave_spec.target != completion.target
            || wave_spec.revision != completion.revision
            || wave_spec.selected.is_empty()
            || wave_spec.selected.iter().collect::<BTreeSet<_>>().len() != wave_spec.selected.len()
            || wave_spec
                .selected
                .iter()
                .any(|member| !revision.spec.selected.contains(member))
        {
            return Err(WaveError::Invalid(
                "historical source revision binding".into(),
            ));
        }
        let (released, revision_body): (bool, Vec<u8>) = store.read_connection().query_row(
            "SELECT released,body FROM local_target_revisions WHERE revision=?1",
            [revision_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let revision_json: Value = serde_json::from_slice(&revision_body)?;
        if released && revision_json.get("revision_bindings").is_some() {
            return Err(WaveError::ResolutionUnsupported);
        }
        let revision_ids = if released {
            None
        } else {
            local_target::load_revision_under_response(store, &revision_id, response)?
                .revision_bindings
                .map(|bindings| bindings.revision_ids())
                .transpose()?
        };

        let revision_baseline = revision.spec.baseline.as_str();
        let baseline_snapshot = super::super::snapshot(&wave_spec.baseline)?;
        let baseline = archive::retained(store, &baseline_snapshot)?
            .ok_or(crate::local_target::TargetError::Missing)?;
        let (expected_commit, expected_accepted, expected_profile, expected_prior) =
            if let Some(prior_text) = wave_spec.prior_completion.as_deref() {
                let prior_key = super::super::id(prior_text)?;
                if prior_key == *key {
                    return Err(WaveError::Invalid("historical completion cycle".into()));
                }
                let (prior_completion, prior_wave) =
                    super::super::accepted_completion(store, &prior_key, wave_spec.sequence)?;
                if prior_completion.target != completion.target
                    || prior_wave.issuer != wave_spec.issuer
                {
                    return Err(WaveError::Stale);
                }
                verify_historical_completion(
                    store,
                    &historical_identity(&prior_key, &prior_completion, &prior_wave.issuer),
                )
                .map_err(|_| WaveError::Stale)?;
                verify_historical_source_inner(
                    store,
                    response,
                    &prior_key,
                    &prior_completion,
                    &prior_wave,
                    seen,
                    depth + 1,
                )?;
                let relation = classify_revision_relation(
                    &prior_completion.revision,
                    &wave_spec.revision,
                    &prior_completion.source,
                    &wave_spec.baseline,
                    revision_baseline,
                    &prior_wave.selected,
                    &wave_spec.selected,
                )?;
                let accepted = if relation == RevisionRelation::Same {
                    let original_baseline_snapshot = snapshot(revision_baseline)?;
                    require_completion_root(
                        store,
                        key,
                        "snapshot",
                        original_baseline_snapshot.as_str(),
                    )?;
                    let original_baseline = archive::retained(store, &original_baseline_snapshot)?
                        .ok_or(crate::local_target::TargetError::Missing)?;
                    vec![original_baseline.commit]
                } else {
                    Vec::new()
                };
                let members = if relation == RevisionRelation::Same {
                    prior_wave.selected.clone()
                } else {
                    Vec::new()
                };
                (
                    CommitOid::parse(&prior_completion.accepted_commit)?,
                    accepted,
                    super::super::ACCEPTED_BASELINE_TEXT_PROFILE,
                    Some(serde_json::json!({
                        "completion": prior_key.as_str(),
                        "members": members,
                    })),
                )
            } else {
                if wave_spec.baseline != revision_baseline {
                    return Err(WaveError::Invalid(
                        "historical initial wave differs from its revision baseline".into(),
                    ));
                }
                (
                    baseline.commit.clone(),
                    Vec::new(),
                    composer::PROVISIONAL_TEXT_PROFILE,
                    None,
                )
            };

        let expected_catalog = revision.spec.catalog()?;
        let expected_request = CompositionRequest {
            baseline: expected_commit.clone(),
            accepted: expected_accepted.clone(),
            catalog: expected_catalog,
            deliveries: wave_spec.selected.clone(),
            budget: CompositionBudget {
                max_contributions: wave_spec.policy.max_group,
                ..CompositionBudget::default()
            },
        };
        if source.request.baseline != expected_request.baseline
            || source.request.accepted != expected_request.accepted
            || source.request.catalog != expected_request.catalog
            || source.request.deliveries != expected_request.deliveries
            || source.request.budget != expected_request.budget
            || source.requirements
                != revision
                    .spec
                    .requirements
                    .iter()
                    .map(|id| RequirementRef {
                        id: id.clone(),
                        path: None,
                    })
                    .collect::<Vec<_>>()
            || payload.requirements != super::super::requirement_payloads(&source.requirements)
            || candidate.producer.profile() != expected_profile
            || recipe_json_acceptance_baseline(&recipe.object, store)? != expected_prior
        {
            return Err(WaveError::Invalid(
                "historical source request, requirements, or prior binding".into(),
            ));
        }

        let recipe_bytes = archive::read_object_bounded(
            store,
            &recipe.object,
            super::super::COMPOSITION_SOURCE_MAX_BYTES,
        )?;
        let recipe_record = Record::decode(&recipe_bytes, &[&composer::COMPOSITION_RECIPE_SCHEMA])
            .map_err(|error| WaveError::Invalid(format!("composition recipe: {error}")))?;
        if recipe_record.id() != recipe.id || recipe_record.canonical_bytes() != recipe_bytes {
            return Err(WaveError::Invalid(
                "historical composition recipe digest".into(),
            ));
        }
        let recipe_json: Value = serde_json::from_slice(&recipe_bytes)?;
        let seeded_recipe = recipe_json.get("seeded_conflict").is_some();
        match (historical_synthesis.as_ref(), seeded_recipe) {
            (None, false) => {
                if candidate.mode != CompositionMode::Text
                    || candidate.subject.as_str() != completion.source
                    || candidate.commit.as_str() != completion.candidate_commit
                    || candidate.tree != completion.candidate_tree
                {
                    return Err(WaveError::Invalid(
                        "historical direct composition candidate binding".into(),
                    ));
                }
            }
            (Some(proof), false) => {
                // Direct synthesis leaves the original Text source and recipe
                // intact. The accepted candidate is the settled resolver
                // output, not the candidate in that original composition.
                if candidate.mode != CompositionMode::Text
                    || proof.candidate_subject.as_str() != completion.source
                    || proof.candidate_commit.as_str() != completion.candidate_commit
                {
                    return Err(WaveError::Invalid(
                        "historical direct synthesized candidate binding".into(),
                    ));
                }
            }
            (Some(_), true) => {
                if candidate.mode != CompositionMode::Hybrid
                    || candidate.subject.as_str() != completion.source
                    || candidate.commit.as_str() != completion.candidate_commit
                    || candidate.tree != completion.candidate_tree
                {
                    return Err(WaveError::Invalid(
                        "historical seeded hybrid candidate binding".into(),
                    ));
                }
            }
            (None, true) => {
                return Err(WaveError::Invalid(
                    "historical seeded recipe has no synthesized result".into(),
                ));
            }
        }
        if recipe_json["candidate"].as_str() != Some(candidate.subject.as_str())
            || recipe_json["candidate_commit"].as_str() != Some(candidate.commit.as_str())
            || recipe_json["baseline"].as_str() != Some(wave_spec.baseline.as_str())
            || recipe_json["baseline_commit"].as_str() != Some(expected_commit.as_str())
            || recipe_json["profile"].as_str() != Some(expected_profile)
            || (seeded_recipe && historical_synthesis.is_none())
        {
            return Err(WaveError::Invalid(
                "historical composition recipe binding".into(),
            ));
        }
        if let (Some(seeded), Some(proof), Some(request), Some(result)) = (
            recipe_json.get("seeded_conflict"),
            historical_synthesis.as_ref(),
            request_ref.as_ref(),
            result_ref.as_ref(),
        ) {
            let seeded_request =
                super::super::seeded_recipe_record_ref(seeded, "resolution_request")?;
            let seeded_source =
                super::super::seeded_recipe_record_ref(seeded, "composition_source")?;
            let seeded_plan = super::super::seeded_recipe_record_ref(seeded, "composition_plan")?;
            let seeded_result =
                super::super::seeded_recipe_record_ref(seeded, "resolution_result")?;
            let prefix_len = proof
                .request
                .contents()
                .len()
                .checked_add(1)
                .ok_or_else(|| {
                    WaveError::Invalid("historical seed prefix length overflow".into())
                })?;
            let order = seeded["order"]
                .as_array()
                .ok_or_else(|| WaveError::Invalid("historical seeded order".into()))?;
            let suffix = seeded["suffix"]
                .as_array()
                .ok_or_else(|| WaveError::Invalid("historical seeded suffix".into()))?;
            let expected_suffix = order
                .iter()
                .skip(prefix_len)
                .map(|entry| {
                    entry["id"]
                        .as_str()
                        .map(Value::from)
                        .ok_or_else(|| WaveError::Invalid("historical seeded order id".into()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let seed_candidate = &seeded["seed_candidate"];
            let seed_tree = seed_candidate["tree"]
                .as_str()
                .ok_or_else(|| WaveError::Invalid("historical seed tree".into()))?;
            if seeded_request != *request
                || seeded_result != *result
                || seeded["schema"].as_str() != Some(composer::SEEDED_CONFLICT_RECIPE_SCHEMA_NAME)
                || seeded["version"].as_u64() != Some(1)
                || seeded["trust"].as_str() != Some("unverified")
                || seeded["input_manifest_sha256"].as_str()
                    != Some(proof.input_manifest.sha256.as_str())
                || seed_candidate["subject"].as_str() != Some(proof.candidate_subject.as_str())
                || seed_candidate["commit"].as_str() != Some(proof.candidate_commit.as_str())
                || seed_tree.is_empty()
                || seeded["prefix_len"].as_u64() != Some(prefix_len as u64)
                || seeded["selected"] != serde_json::to_value(&wave_spec.selected)?
                || suffix != &expected_suffix
                || order.len() != wave_spec.selected.len()
                || order
                    .iter()
                    .zip(&wave_spec.selected)
                    .any(|(entry, selected)| entry["id"].as_str() != Some(selected.as_str()))
            {
                return Err(WaveError::Invalid(
                    "historical seeded recipe does not match its settled prefix and suffix".into(),
                ));
            }
            for reference in [seeded_source.object.hex(), seeded_plan.object.hex()] {
                require_completion_root(store, key, "object", &reference)?;
            }
        }
        let usage = source.composition.usage;
        let budget = source.request.budget;
        if usage.contributions > budget.max_contributions
            || usage.paths > budget.max_paths
            || usage.bytes > budget.max_bytes
            || usage.merges > budget.max_merges
            || recipe_json["deliveries"].as_u64() != Some(source.request.deliveries.len() as u64)
            || recipe_json["budget"]
                != serde_json::json!({
                    "limits": {
                        "contributions": budget.max_contributions,
                        "paths": budget.max_paths,
                        "bytes": budget.max_bytes.to_string(),
                        "merges": budget.max_merges,
                    },
                    "used": {
                        "contributions": usage.contributions,
                        "paths": usage.paths,
                        "bytes": usage.bytes.to_string(),
                        "merges": usage.merges,
                    },
                })
        {
            return Err(WaveError::Invalid(
                "historical composition budget binding".into(),
            ));
        }

        let order = recipe_json["order"]
            .as_array()
            .ok_or_else(|| WaveError::Invalid("historical recipe order".into()))?;
        let selected: BTreeSet<&str> = wave_spec.selected.iter().map(String::as_str).collect();
        let ordered: BTreeSet<&str> = source
            .composition
            .order
            .iter()
            .map(String::as_str)
            .collect();
        if source.composition.order.len() != selected.len()
            || ordered.len() != source.composition.order.len()
            || ordered != selected
            || order.len() != source.composition.order.len()
            || candidate.inputs.len() != order.len()
        {
            return Err(WaveError::Invalid(
                "historical recipe does not cover the full selected order".into(),
            ));
        }
        for ((entry, contribution_id), input) in order
            .iter()
            .zip(&source.composition.order)
            .zip(&candidate.inputs)
        {
            let contribution = source
                .request
                .catalog
                .iter()
                .find(|item| item.id == *contribution_id)
                .ok_or_else(|| WaveError::Invalid("historical recipe contribution".into()))?;
            let lineage = contribution
                .lineage
                .as_ref()
                .ok_or_else(|| WaveError::Invalid("historical recipe lineage".into()))?;
            let retained = archive::retained_contribution(store, lineage)?
                .ok_or(crate::local_target::TargetError::Missing)?;
            let mut expected_entry = serde_json::json!({
                "id": contribution_id,
                "lineage": lineage.as_str(),
                "base": retained.base.snapshot_id.as_str(),
                "result": retained.result.snapshot_id.as_str(),
            });
            if let Some(revision_id) = revision_ids
                .as_ref()
                .and_then(|ids| ids.get(contribution_id))
            {
                expected_entry["revision"] = Value::String(revision_id.as_str().to_owned());
            }
            if entry != &expected_entry
                || input.base != retained.base.commit
                || input.result != retained.result.commit
                || input.base_snapshot.as_ref() != Some(&retained.base.snapshot_id)
                || input.result_snapshot.as_ref() != Some(&retained.result.snapshot_id)
            {
                return Err(WaveError::Invalid(
                    "historical recipe input differs from its retained lineage".into(),
                ));
            }
            require_completion_root(store, key, "contribution", lineage.as_str())?;
            require_completion_root(store, key, "snapshot", retained.base.snapshot_id.as_str())?;
            require_completion_root(store, key, "snapshot", retained.result.snapshot_id.as_str())?;
        }
        require_completion_root(store, key, "object", source_ref.object.hex().as_str())?;
        require_completion_root(store, key, "object", recipe.object.hex().as_str())?;
        require_completion_root(store, key, "snapshot", candidate.subject.as_str())?;
        require_completion_root(store, key, "snapshot", baseline_snapshot.as_str())?;
        archive::retained(store, &baseline_snapshot)?
            .ok_or(crate::local_target::TargetError::Missing)?;
        archive::retained(store, &candidate.subject)?
            .ok_or(crate::local_target::TargetError::Missing)?;
        Ok(())
    })();
    seen.remove(key.as_str());
    result
}
