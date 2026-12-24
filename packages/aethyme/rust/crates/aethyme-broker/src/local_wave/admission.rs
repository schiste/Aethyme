//! Admitting contributions into a wave.

use super::*;

fn admission_phase(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    observed: &target::ControllerStatus,
    waiting: bool,
) -> Result<(), WaveError> {
    let phase = if waiting {
        Phase::WaitingForInput
    } else {
        Phase::Admitting
    };
    if observed.phase == phase {
        return Ok(());
    }
    let revision = observed.revision.as_ref().ok_or(TargetError::Missing)?;
    let changed = store.connection().execute(
        "UPDATE local_targets SET phase=?4, resume_phase=?5, version=version+1 WHERE target=?1 AND active_revision=?2 AND version=?3",
        params![owner.target(),revision.as_str(),observed.version,if waiting { "waiting_for_input" } else { "admitting" },if waiting { Some("admitting") } else { None }],
    )?;
    if changed != 1 {
        return Err(WaveError::Stale);
    }
    Ok(())
}

fn block_admission(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    observed: &target::ControllerStatus,
    members: &[String],
    unsupported: bool,
    detail: &str,
) -> Result<Admission, WaveError> {
    let revision = observed.revision.as_ref().ok_or(TargetError::Missing)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute("UPDATE local_targets SET phase='blocked_requirement', resume_phase=NULL, version=version+1 WHERE target=?1 AND active_revision=?2 AND version=?3", params![owner.target(),revision.as_str(),observed.version])? != 1 {
        return Err(WaveError::Stale);
    }
    for member in members {
        tx.execute("UPDATE local_target_dispositions SET status=?3, detail=?4 WHERE revision=?1 AND contribution=?2 AND status='pending'", params![revision.as_str(),member,if unsupported { "unsupported" } else { "blocked" },detail])?;
    }
    tx.commit()?;
    Ok(Admission::Blocked {
        detail: detail.into(),
    })
}

/// Freeze oldest-ready dependency/atomic closures. New arrivals are excluded
/// from an existing wave. A timed call recovers without a notification.
pub fn admit(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    policy: WavePolicy,
    now_ms: i64,
) -> Result<Admission, WaveError> {
    crate::local_capture_notice::admit_for_owner(store, owner, policy, now_ms).map_err(|error| {
        match error {
            crate::local_capture_notice::NoticeError::Wave(wave) => wave,
            other => WaveError::CaptureNotice(other.to_string()),
        }
    })
}

/// Admission primitive for the owner tick after capture notices have been
/// drained while the ingress lock remains held.
pub(crate) fn admit_after_notices(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    policy: WavePolicy,
    now_ms: i64,
    _authority: &crate::local_authority::Guard,
) -> Result<Admission, WaveError> {
    policy.validate()?;
    if now_ms < 0 {
        return Err(WaveError::Invalid("negative clock".into()));
    }
    let observed = target::status(store, owner.target())?;
    let revision = observed.revision.as_ref().ok_or(TargetError::Missing)?;
    let existing: Option<String> = store.read_connection().query_row(
        "SELECT wave FROM local_waves WHERE target = ?1 AND phase IN ('frozen','composing','verifying','outcome_unknown')", [owner.target()], |r| r.get(0)).optional()?;
    if let Some(existing) = existing {
        let wave = load(store, &id(&existing)?)?;
        if wave.spec.revision != revision.as_str() {
            return Err(WaveError::Stale);
        }
        return Ok(Admission::Existing(wave));
    }
    if !matches!(
        observed.phase,
        Phase::Idle | Phase::Admitting | Phase::WaitingForInput | Phase::PublicationConfirmed
    ) {
        return Err(TargetError::Frozen.into());
    }
    let pinned = target::load_revision(store, revision)?;
    if pinned.spec.composer_profile != composer::PROVISIONAL_TEXT_PROFILE {
        return block_admission(
            store,
            owner,
            &observed,
            &pinned.spec.selected,
            true,
            "unsupported composer profile",
        );
    }
    // `admit_for_owner` holds the archive shared guard through this call.
    // Reopening the same flock below the ingress lock can wait behind a
    // queued reclamation writer while this tick already holds a shared guard.
    let baseline =
        archive::retained(store, &snapshot(&pinned.spec.baseline)?)?.ok_or(TargetError::Missing)?;
    let groups = composer::validate_retained_selection(
        store,
        baseline,
        pinned.spec.catalog()?,
        pinned.spec.selected.clone(),
    )?
    .map_err(|(reason, detail)| TargetError::SelectionRefused { reason, detail })?;
    let arrivals: BTreeMap<String, (i64,i64)> = store.read_connection().prepare(
        "SELECT contribution, sequence, first_seen_ms FROM local_wave_arrivals WHERE revision = ?1")?
        .query_map([revision.as_str()], |r| Ok((r.get(0)?, (r.get(1)?,r.get(2)?))))?.collect::<Result<_,_>>()?;
    let dispositions: BTreeMap<_, _> = target::dispositions(store, revision)?
        .into_iter()
        .map(|d| (d.contribution, d.status))
        .collect();
    let mut ready = Vec::new();
    let mut missing = Vec::new();
    for group in groups {
        if group.iter().any(|c| {
            !matches!(
                dispositions.get(c),
                Some(target::Disposition::Pending | target::Disposition::Delivered)
            )
        }) {
            continue;
        }
        let group: Vec<_> = group
            .into_iter()
            .filter(|c| dispositions.get(c) == Some(&target::Disposition::Pending))
            .collect();
        if group.is_empty() {
            continue;
        }
        if group.iter().all(|c| arrivals.contains_key(c)) {
            let sequence = group
                .iter()
                .map(|c| arrivals[c].0)
                .max()
                .expect("nonempty group");
            let ready_at = group
                .iter()
                .map(|c| arrivals[c].1)
                .max()
                .expect("nonempty group");
            ready.push((sequence, ready_at, group));
        } else {
            missing.extend(group.into_iter().filter(|c| !arrivals.contains_key(c)));
        }
    }
    ready.sort_by_key(|(sequence, _, _)| *sequence);
    let Some((_, ready_at, oldest)) = ready.first() else {
        return if missing.is_empty() && observed.phase == Phase::PublicationConfirmed {
            Ok(Admission::WaitingForInput { missing })
        } else if missing.is_empty() {
            block_admission(
                store,
                owner,
                &observed,
                &[],
                false,
                "no pending supported contribution group",
            )
        } else {
            admission_phase(store, owner, &observed, true)?;
            Ok(Admission::WaitingForInput { missing })
        };
    };
    let until_ms = ready_at.saturating_add(policy.debounce_ms);
    if now_ms < until_ms {
        admission_phase(store, owner, &observed, false)?;
        return Ok(Admission::Debouncing { until_ms });
    }
    if oldest.len() > policy.max_group {
        return block_admission(
            store,
            owner,
            &observed,
            oldest,
            false,
            "oldest ready group exceeds the authorized group allowance",
        );
    }
    let dedicated = oldest.len() > policy.batch_width
        || now_ms.saturating_sub(*ready_at) >= policy.age_promotion_ms;
    let mut selected = oldest.clone();
    if !dedicated {
        for (_, _, group) in ready.iter().skip(1) {
            if selected.len() + group.len() <= policy.batch_width {
                selected.extend(group.iter().cloned());
            }
        }
    }
    let prior_completion = prior_completion::latest_for_admission(store, owner, &pinned)?;
    if let Some(key) = &prior_completion {
        let (completion, previous) = accepted_completion(store, key, i64::MAX)?;
        let same_revision = completion.revision == revision.as_str();
        if completion.target != owner.target()
            || (!same_revision && completion.source != pinned.spec.baseline)
            || previous.target != owner.target()
            || previous.issuer != owner.issuer()
        {
            return Err(WaveError::Stale);
        }
        let delivered: BTreeSet<_> = dispositions
            .iter()
            .filter(|(_, d)| **d == target::Disposition::Delivered)
            .map(|(c, _)| c.as_str())
            .collect();
        if same_revision {
            let prior_members: BTreeSet<_> = previous.selected.iter().map(String::as_str).collect();
            let catalog_members: BTreeSet<_> = pinned
                .spec
                .contributions
                .iter()
                .map(|contribution| contribution.id.as_str())
                .collect();
            if prior_members.len() != previous.selected.len()
                || prior_members != delivered
                || previous
                    .selected
                    .iter()
                    .any(|member| !catalog_members.contains(member.as_str()))
            {
                return Err(WaveError::Invalid(
                    "delivered members do not match prior accepted wave".into(),
                ));
            }
            let current_members = std::mem::take(&mut selected);
            selected = previous.selected;
            selected.extend(current_members);
        } else if !delivered.is_empty() {
            return Err(WaveError::Invalid(
                "new revision cannot inherit delivered contribution identities".into(),
            ));
        }
    } else if dispositions
        .values()
        .any(|d| *d == target::Disposition::Delivered)
    {
        return Err(WaveError::Invalid(
            "delivered members have no private completion".into(),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    selected.retain(|member| seen.insert(member.clone()));
    if selected.len() > policy.max_group {
        return Err(WaveError::Invalid(
            "cumulative selection exceeds finite allowance".into(),
        ));
    }
    let prior_completion = prior_completion.map(|key| key.to_string());
    let next_baseline = prior_completion
        .as_ref()
        .map(|key| {
            crate::local_controller::load(store, &id(key)?)
                .map(|c| c.source)
                .map_err(|e| WaveError::Invalid(e.to_string()))
        })
        .transpose()?
        .unwrap_or_else(|| pinned.spec.baseline.clone());
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let sequence: i64 = tx.query_row(
        "SELECT coalesce(max(sequence), 0) + 1 FROM local_waves WHERE target = ?1",
        [owner.target()],
        |r| r.get(0),
    )?;
    let spec = WaveSpec {
        target: owner.target().into(),
        issuer: owner.issuer().into(),
        revision: revision.to_string(),
        objective_authorization: pinned.spec.objective_authorization,
        sequence,
        baseline: next_baseline,
        prior_completion,
        selected,
        policy,
    };
    let bytes = serde_json::to_vec(&serde_json::json!({ "schema": SCHEMA_NAME, "spec": spec }))?;
    let record =
        Record::decode(&bytes, &[&SCHEMA]).map_err(|e| WaveError::Invalid(e.to_string()))?;
    let wave = record.id();
    let changed = tx.execute("UPDATE local_targets SET phase = 'wave_frozen', resume_phase = NULL, version = version + 1 WHERE target = ?1 AND active_revision = ?2 AND version = ?3", params![owner.target(), revision.as_str(), observed.version])?;
    if changed != 1 {
        return Err(WaveError::Stale);
    }
    tx.execute("INSERT INTO local_waves (wave,target,revision,sequence,body,phase) VALUES (?1,?2,?3,?4,?5,'frozen')", params![wave.as_str(),owner.target(),revision.as_str(),sequence,record.canonical_bytes()])?;
    for contribution in &spec.selected {
        tx.execute("UPDATE local_target_dispositions SET status = 'in_wave' WHERE revision = ?1 AND contribution = ?2 AND status = 'pending'", params![revision.as_str(),contribution])?;
    }
    tx.commit()?;
    Ok(Admission::Frozen(load(store, &wave)?))
}
