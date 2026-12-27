//! Raising a request for checks the native gates failed.

use super::*;

pub(super) fn trusted_native_failed_checks(observation: &serde_json::Value) -> Vec<FailedCheck> {
    if observation["current_authority"] != true || observation["status"] != "failed" {
        return Vec::new();
    }
    let Some(gates) = observation["gates"].as_array() else {
        return Vec::new();
    };
    let failed = gates
        .iter()
        .filter(|gate| gate["status"] != "pass")
        .collect::<Vec<_>>();
    if failed.is_empty()
        || failed.iter().any(|gate| {
            gate["status"] != "fail"
                || gate["host_fault"] == true
                // A rerun may differ, so no repair is requested for it.
                || gate["environment_text_test_failure"] == true
                || !matches!(
                    gate["failure_class"].as_str(),
                    Some("test_failure" | "build_failure" | "cached_prior_fail")
                )
        })
    {
        return Vec::new();
    }
    failed
        .into_iter()
        .map(|gate| {
            let name = gate["gate"].as_str()?;
            let definition = gate["definition_hash"].as_str()?;
            if name.is_empty()
                || name.len() > 256
                || name.bytes().any(|byte| byte.is_ascii_control())
                || definition.len() != 64
                || !definition
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return None;
            }
            Some(FailedCheck {
                check: format!("native-gate:{name}:{definition}"),
            })
        })
        .collect::<Option<Vec<_>>>()
        .filter(|checks| !checks.is_empty())
        .unwrap_or_default()
}

pub(super) struct FailedCheckRequestContext<'a> {
    pub(super) owner: &'a ControllerOwner,
    pub(super) repo: &'a Path,
    pub(super) spec: &'a RunSpec,
    pub(super) wave_id: &'a RecordId,
    pub(super) cancel: &'a AtomicBool,
    pub(super) source: Option<&'a wave::CompositionSource>,
}

pub(super) fn raise_failed_check_request(
    store: &mut CollaborationStore,
    context: FailedCheckRequestContext<'_>,
    checks: Vec<FailedCheck>,
) -> Result<Option<&'static str>, ControllerError> {
    if checks.is_empty() {
        return Ok(None);
    }
    let Some(source) = context.source else {
        // Legacy/resumed waves without their exact original composition may
        // still be verified, but never synthesize context for a new request.
        return Ok(Some(
            "legacy wave has no retained composition context for resolution",
        ));
    };
    check(store, context.owner, context.spec, context.cancel)?;
    match wave::raise_resolution_for_failed_checks(
        store,
        context.owner,
        context.repo,
        context.wave_id,
        source,
        &checks,
        context.cancel,
    ) {
        Ok(_) => {}
        Err(wave::WaveError::ResolutionUnsupported) => {
            return Ok(Some(
                "accepted-baseline incremental resolution is unsupported",
            ));
        }
        Err(error) => return Err(error.into()),
    }
    check(store, context.owner, context.spec, context.cancel)?;
    Ok(None)
}
