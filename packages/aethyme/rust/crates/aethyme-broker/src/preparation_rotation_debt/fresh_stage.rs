//! Making sure the fresh stage exists.

use super::*;

pub(super) fn ensure_fresh_stage_with_root_guard(
    cache_root: &Path,
    debt: &RotationDebt,
    allow_legacy_adoption: bool,
    validate_root: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<FreshStageProof> {
    debt.validate()?;
    validate_root()?;
    let root = open_cache_root(cache_root)?;
    let root_identity = identity_for_directory(&root)?;
    if !root_identity.same_directory(&debt.cache_root) {
        return Err(invalid_record(
            "cache root changed before stage preparation",
        ));
    }

    let stage_name = RotationDebt::fresh_stage_component(&debt.repository)?;
    let intent_name = RotationDebt::fresh_stage_intent_component(&debt.repository)?;
    let intent_scratch_name = RotationDebt::fresh_stage_intent_scratch_component(&debt.repository)?;
    let proof_name = RotationDebt::fresh_stage_proof_component(&debt.repository)?;
    let proof_scratch_name = RotationDebt::fresh_stage_proof_scratch_component(&debt.repository)?;

    if let Some(proof_file) = read_component(root.as_raw_fd(), &proof_name)? {
        let proof = decode_fresh_stage_proof(proof_file, debt)?;
        validate_fresh_stage_state(&root, &proof)?;
        if let Some(intent_file) = read_component(root.as_raw_fd(), &intent_name)? {
            let intent = decode_fresh_stage_intent(intent_file, debt)?;
            if intent.source != proof.source
                || intent.adopted_identity.as_ref().is_some_and(|id| {
                    proof.source != FreshStageSource::LegacyAdoption || id != &proof.fresh_store
                })
            {
                return Err(invalid_record("fresh-stage intent differs from its proof"));
            }
            validate_root()?;
            remove_control_file(
                &root,
                &intent_name,
                &serde_json::to_vec(&intent).map_err(|error| {
                    invalid_record(&format!("could not encode fresh-stage intent: {error}"))
                })?,
            )?;
        }
        if read_component(root.as_raw_fd(), &proof_scratch_name)?.is_some() {
            return Err(invalid_record(
                "fresh-stage proof has an unpublished scratch",
            ));
        }
        return Ok(proof);
    }

    if let Some(proof_scratch) = read_component(root.as_raw_fd(), &proof_scratch_name)? {
        let intent_file = read_component(root.as_raw_fd(), &intent_name)?
            .ok_or_else(|| invalid_record("fresh-stage proof scratch has no durable intent"))?;
        let intent = decode_fresh_stage_intent(intent_file, debt)?;
        validate_fresh_stage_source(&root, &intent)?;
        match intent.source {
            FreshStageSource::LegacyAdoption => {}
            FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal => {
                let stage = directory_identity_at(root.as_raw_fd(), &stage_name)?
                    .ok_or_else(|| invalid_record("fresh-stage proof scratch has no stage"))?;
                if !stage.same_filesystem(&debt.cache_root) {
                    return Err(invalid_record("fresh-stage proof scratch stage is foreign"));
                }
                let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                if !is_owned_cache_directory(&directory.metadata()?)
                    || !directory_is_empty(&directory)?
                {
                    return Err(invalid_record(
                        "fresh-stage proof scratch stage is not an empty private directory",
                    ));
                }
            }
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &proof_scratch_name, &proof_scratch)?;
        root.sync_all()?;
    }
    if let Some(intent_scratch) = read_component(root.as_raw_fd(), &intent_scratch_name)? {
        // Intent publication happens before stage creation. With no committed
        // intent or proof, this private partial record cannot authorize any
        // filesystem transition and may be removed only while the stage name
        // is still absent.
        if entry_exists(root.as_raw_fd(), &stage_name)?
            || entry_exists(root.as_raw_fd(), &intent_name)?
        {
            return Err(invalid_record(
                "fresh-stage intent scratch conflicts with a staged directory",
            ));
        }
        validate_root()?;
        remove_scratch(root.as_raw_fd(), &intent_scratch_name, &intent_scratch)?;
        root.sync_all()?;
    }

    let intent = match read_component(root.as_raw_fd(), &intent_name)? {
        Some(file) => decode_fresh_stage_intent(file, debt)?,
        None => {
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record(
                    "unowned fresh-stage directory has no durable intent",
                ));
            }
            let intent = select_fresh_stage_intent(&root, debt, allow_legacy_adoption)?;
            validate_fresh_stage_source(&root, &intent)?;
            let bytes = encode_fresh_stage_intent(&intent)?;
            validate_root()?;
            publish_control_file_with_root_guard(
                &root,
                &intent_name,
                &intent_scratch_name,
                &bytes,
                validate_root,
            )?;
            intent
        }
    };
    validate_fresh_stage_source(&root, &intent)?;

    let fresh_store = match (&intent.source, &intent.adopted_identity) {
        (FreshStageSource::LegacyAdoption, Some(identity)) => {
            if entry_exists(root.as_raw_fd(), &stage_name)? {
                return Err(invalid_record(
                    "legacy adopted cache conflicts with a staging directory",
                ));
            }
            identity.clone()
        }
        (FreshStageSource::CanonicalOriginal | FreshStageSource::RetiredOriginal, None) => {
            let stage = match directory_identity_at(root.as_raw_fd(), &stage_name)? {
                Some(identity) => {
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !is_owned_cache_directory(&directory.metadata()?)
                        || !directory_is_empty(&directory)?
                    {
                        return Err(invalid_record(
                            "staged replacement is not a private empty cache directory",
                        ));
                    }
                    identity
                }
                None => {
                    let mode = 0o700 as libc::mode_t;
                    validate_root()?;
                    // SAFETY: root is a live directory descriptor and stage_name is a
                    // validated single component. mkdirat cannot replace an entry.
                    if unsafe { libc::mkdirat(root.as_raw_fd(), stage_name.as_ptr(), mode) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    root.sync_all()?;
                    let directory = open_directory_at(root.as_raw_fd(), &stage_name)?;
                    if !is_owned_cache_directory(&directory.metadata()?)
                        || !directory_is_empty(&directory)?
                    {
                        return Err(invalid_record(
                            "new staged replacement is not a private empty cache directory",
                        ));
                    }
                    identity_for_directory(&directory)?
                }
            };
            if stage.same_directory(&debt.original_store)
                || !stage.same_filesystem(&debt.cache_root)
            {
                return Err(invalid_record(
                    "staged replacement does not have a distinct recorded identity",
                ));
            }
            stage
        }
        _ => return Err(invalid_record("fresh-stage intent has an invalid source")),
    };

    validate_fresh_stage_source(&root, &intent)?;
    let proof = FreshStageProof::new(&intent, fresh_store)?;
    let proof_bytes = proof.encode()?;
    validate_root()?;
    publish_control_file_with_root_guard(
        &root,
        &proof_name,
        &proof_scratch_name,
        &proof_bytes,
        validate_root,
    )?;
    validate_fresh_stage_state(&root, &proof)?;
    if let Some(intent_file) = read_component(root.as_raw_fd(), &intent_name)? {
        let current = decode_fresh_stage_intent(intent_file, debt)?;
        if current != intent {
            return Err(invalid_record("fresh-stage intent changed before removal"));
        }
        validate_root()?;
        remove_control_file(&root, &intent_name, &encode_fresh_stage_intent(&intent)?)?;
    }
    Ok(proof)
}
