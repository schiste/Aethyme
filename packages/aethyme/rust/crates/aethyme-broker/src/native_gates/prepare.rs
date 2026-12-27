//! Preparing a native gate job.

use super::*;

/// Freeze a single-dispatch job before any native code executes.
pub fn prepare(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    wave_id: &RecordId,
) -> Result<Job, NativeGateError> {
    let _archive_guard = crate::collaboration_gc::archive_use(store)?;
    let _response_guard = crate::collaboration_sensitive::response_use(store)?;
    let (w, source) =
        wave::load_composition_source(store, owner, broker.repo_handle().root(), wave_id)?;
    let synthesized = wave::read_synthesized_wave_result(store, broker.repo_handle().root(), &w)?;
    let (base, subject, tree, candidate_commit, inputs, recipe, synthesized_group, synthesis) =
        if let Some((synthesis, provenance)) = synthesized {
            let seeded = if let Some(source) = source.as_ref() {
                if let Some(recipe) = source.composition.recipe.as_ref() {
                    let bytes = archive::read_object(store, &recipe.object)?;
                    let body: Value = serde_json::from_slice(&bytes)?;
                    body.get("seeded_conflict").is_some()
                } else {
                    false
                }
            } else {
                false
            };
            if seeded {
                let candidate = source
                    .as_ref()
                    .and_then(|source| source.composition.outcome.candidate())
                    .ok_or(NativeGateError::Mismatch)?;
                if candidate.mode != crate::composition::CompositionMode::Hybrid
                    || Some(&candidate.subject) != w.candidate_snapshot.as_ref()
                    || Some(&candidate.commit) != w.candidate_commit.as_ref()
                {
                    return Err(NativeGateError::Binding(
                        "seeded suffix source is not the current hybrid wave candidate",
                    ));
                }
                (
                    candidate.baseline.as_str().to_owned(),
                    candidate.subject.to_string(),
                    candidate.tree.clone(),
                    candidate.commit.as_str().to_owned(),
                    candidate
                        .inputs
                        .iter()
                        .map(|input| input.result.as_str().to_owned())
                        .collect(),
                    w.recipe_object.map(|object| object.hex()),
                    Some(provenance),
                    Some(synthesis),
                )
            } else {
                (
                    synthesis.candidate.baseline.as_str().to_owned(),
                    synthesis.candidate.subject.to_string(),
                    synthesis.candidate.tree.clone(),
                    synthesis.candidate.commit.as_str().to_owned(),
                    synthesis
                        .candidate
                        .inputs
                        .iter()
                        .map(|input| input.result.as_str().to_owned())
                        .collect(),
                    w.recipe_object.map(|object| object.hex()),
                    Some(provenance),
                    Some(synthesis),
                )
            }
        } else {
            let recipe = w.recipe_object.ok_or(NativeGateError::Mismatch)?;
            let bytes = archive::read_object(store, &recipe)?;
            let rec = Record::decode(&bytes, &[&crate::composer::COMPOSITION_RECIPE_SCHEMA])
                .map_err(|error| NativeGateError::Canonical(format!("prepare recipe: {error}")))?;
            if rec.canonical_bytes() != bytes {
                return Err(NativeGateError::Mismatch);
            }
            let body: Value = serde_json::from_slice(&bytes)?;
            let base = body["baseline_commit"]
                .as_str()
                .ok_or(NativeGateError::Mismatch)?
                .to_owned();
            let subject = w
                .candidate_snapshot
                .as_ref()
                .ok_or(NativeGateError::Mismatch)?
                .to_string();
            let candidate_commit = w
                .candidate_commit
                .as_ref()
                .ok_or(NativeGateError::Mismatch)?
                .as_str()
                .to_owned();
            let tree =
                archive::raw_commit_tree(broker.repo_handle().root(), &commit(&candidate_commit)?)?;
            let inputs = recipe_inputs(store, &body)?;
            (
                base,
                subject,
                tree,
                candidate_commit,
                inputs,
                Some(recipe.hex()),
                None,
                None,
            )
        };
    let p = policy(broker.repo_handle().root(), &commit(&base)?)?;
    require_explicit_trust(broker, &p.trust)?;
    let spec = Spec {
        profile: PROFILE.into(),
        repository_root: broker
            .main_root_path()
            .canonicalize()?
            .to_str()
            .ok_or(NativeGateError::Mismatch)?
            .into(),
        repository_common_dir: broker
            .repo_handle()
            .git_common_dir()?
            .canonicalize()?
            .to_str()
            .ok_or(NativeGateError::Mismatch)?
            .into(),
        target: owner.target().into(),
        revision: w.spec.revision.clone(),
        epoch: owner.authority_epoch().as_str().into(),
        wave: wave_id.to_string(),
        recipe,
        synthesized_group,
        baseline: w.spec.baseline.clone(),
        subject,
        base_commit: base,
        tree,
        commit: candidate_commit,
        inputs,
        policy_sha256: p.trust.policy_sha256,
        gate_config_sha256: p.gate_sha,
        graph_config_sha256: p.graph_sha,
        preparation_sha256: p.prepare_sha,
        max_dispatches: 1,
        execution_allowance_seconds: 300,
    };
    if let Some(job) = load_exact_spec(store, &spec)? {
        repository_binding(broker, &job.spec)?;
        if job.roots_released_ms.is_some() {
            return Err(NativeGateError::RootsReleased);
        }
        current(store, owner, &job.spec)?;
        validate_source(store, owner, broker.repo_handle().root(), &job.spec)?;
        return Ok(job);
    }
    current(store, owner, &spec)?;
    validate_source(store, owner, broker.repo_handle().root(), &spec)?;
    let rec = record(&spec)?;
    let object = archive::put_object(store, &rec.canonical_bytes())?;
    let recipe_bytes = if let Some(recipe) = spec.recipe.as_deref() {
        let recipe_digest = digest(recipe)?;
        Some(archive::read_object(store, &recipe_digest)?)
    } else {
        None
    };
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT OR IGNORE INTO local_native_gate_jobs(id,wave,target,revision,epoch,body,state) VALUES(?1,?2,?3,?4,?5,?6,'prepared')",
        params![rec.id().as_str(),spec.wave,spec.target,spec.revision,spec.epoch,rec.canonical_bytes()])?;
    let mut roots = std::collections::BTreeSet::new();
    roots.insert(("snapshot", spec.subject.clone()));
    roots.insert(("snapshot", spec.baseline.clone()));
    roots.insert(("object", object.hex()));
    if let Some(recipe) = &spec.recipe {
        roots.insert(("object", recipe.clone()));
    }
    if let Some(provenance) = &spec.synthesized_group {
        roots.insert(("object", provenance.request_object.clone()));
        roots.insert(("object", provenance.group_object.clone()));
        roots.insert(("object", provenance.input_manifest_sha256.clone()));
        for input in &provenance.inputs {
            roots.insert(("snapshot", input.base_snapshot.clone()));
            roots.insert(("snapshot", input.result_snapshot.clone()));
            roots.insert(("contribution", input.lineage.clone()));
        }
    }
    if let Some(synthesis) = &synthesis {
        for entry in &synthesis.input_manifest.entries {
            if let Some(content) = &entry.sha256 {
                roots.insert(("object", content.clone()));
            }
        }
    }
    for (kind, reference) in roots {
        tx.execute(
            "INSERT OR IGNORE INTO local_native_gate_roots(job,kind,reference) VALUES(?1,?2,?3)",
            params![rec.id().as_str(), kind, reference],
        )?;
    }
    if let Some(bytes) = recipe_bytes.as_deref() {
        let body: Value = serde_json::from_slice(bytes)?;
        for member in body["order"].as_array().ok_or(NativeGateError::Mismatch)? {
            for field in ["base", "result"] {
                tx.execute("INSERT OR IGNORE INTO local_native_gate_roots(job,kind,reference) VALUES(?1,'snapshot',?2)",params![rec.id().as_str(),member[field].as_str().ok_or(NativeGateError::Mismatch)?])?;
            }
            tx.execute("INSERT OR IGNORE INTO local_native_gate_roots(job,kind,reference) VALUES(?1,'contribution',?2)",params![rec.id().as_str(),member["lineage"].as_str().ok_or(NativeGateError::Mismatch)?])?;
        }
    }
    tx.commit()?;
    load(store, &rec.id())
}
