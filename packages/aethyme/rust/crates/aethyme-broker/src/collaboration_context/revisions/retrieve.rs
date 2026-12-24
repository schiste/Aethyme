//! Retrieving the context of pinned revisions.

use super::*;

/// Resolve exact revisions under a consistent SQLite snapshot, then use the
/// existing L3 selector. Missing/corrupt selected revisions refuse the request;
/// a missing prerequisite is an explicit gap. No absence grants authority.
pub fn retrieve_revisions(
    store: &CollaborationStore,
    query: &ContextQuery,
    pins: &[RevisionPin],
    visibility: &dyn Visibility,
) -> Result<ContributionContext, RevisionContextError> {
    let archive_use = archive_read(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(ArchiveError::from)
        .map_err(ContextError::from)?;
    query.budget.check()?;
    if query.scope.is_empty() {
        return Err(ContextError::EmptyScope.into());
    }
    if pins.len() > MAX_CANDIDATES
        || query.scope.len() > MAX_SCOPE_PATHS
        || query
            .scope
            .iter()
            .any(|path| path.len() > MAX_SCOPE_PATH_BYTES)
        || query.analysis.len() > MAX_ANALYSIS_ENVELOPES
        || visibility.name().len() > MAX_SCOPE_PATH_BYTES
    {
        return Err(ContextError::RequestTooLarge.into());
    }
    let mut scope = query.scope.clone();
    scope.sort();
    scope.dedup();
    for path in &scope {
        validate_scope_path(path)?;
    }
    let mut ordered = BTreeMap::new();
    for pin in pins {
        if let Some(previous) = ordered.insert(pin.revision_record_id.clone(), pin)
            && previous != pin
        {
            return Err(RevisionContextError::ConflictingPin);
        }
    }
    let reader = visibility.name().to_string();
    let epoch = visibility.epoch();
    ensure_revocation_triggers(store.read_connection()).map_err(ContextError::from)?;
    let transaction = store
        .read_connection()
        .unchecked_transaction()
        .map_err(ContextError::from)?;
    let revocation = reader_revocation(&transaction, &reader).map_err(ContextError::from)?;
    let binding = resolve_approved_project_binding_with_archive_use(store, &archive_use)?
        .ok_or(IdentityStoreError::Unbound)?;
    let mut visible_pins = Vec::new();
    for pin in ordered.values() {
        // Apply the existing capture visibility boundary before loading data.
        // The resolver verifies the actual capture identity again below.
        let capture: Option<String> = transaction
            .query_row(
                "SELECT lineage_record_id FROM contribution_revisions WHERE revision_record_id=?1",
                [pin.revision_record_id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(ContextError::from)?;
        // Missing and invisible pins have the same public refusal. A caller
        // cannot use exact selection to discover a hidden revision's existence.
        let capture = capture.ok_or(RevisionContextError::RevisionUnavailable)?;
        if !visibility.visible(&capture) {
            return Err(RevisionContextError::RevisionUnavailable);
        }
        visible_pins.push(ContributionRevisionPin {
            revision_record_id: &pin.revision_record_id,
            object_digest: pin.object_digest,
            contribution_id: &pin.contribution_id,
        });
    }
    // The selected set shares one bounded replay. Repeating the complete
    // history per pin would amplify one allowed request by MAX_CANDIDATES.
    let resolved: Vec<_> = resolve_bound_contribution_revisions_with_archive_use(
        store,
        &binding,
        &visible_pins,
        &archive_use,
    )?
    .into_values()
    .collect();
    if resolved
        .iter()
        .any(|revision| !visibility.visible(revision.capture_record_id().as_str()))
    {
        return Err(RevisionContextError::VisibilityChanged);
    }
    let mut analysis = Vec::new();
    let mut related_count = 0;
    let mut related_truncated = false;
    for envelope in &query.analysis {
        let (checked, _producer_status) =
            super::super::checked_analysis_envelope(store, envelope, query.source.as_ref());
        let scoped = envelope_is_scoped(store, &checked, &scope)?;
        let mut summary = AnalysisSummary::of(&checked, query.source.as_ref(), scoped);
        let remaining = MAX_RELATED_PATHS.saturating_sub(related_count);
        related_truncated |= summary.related.len() > remaining;
        summary.related.truncate(remaining);
        related_count += summary.related.len();
        analysis.push(summary);
    }
    let candidates: Vec<Candidate> = resolved
        .iter()
        .map(|resolved| {
            let changed: BTreeSet<Vec<u8>> = resolved
                .identity_transition()
                .changes()
                .iter()
                .flat_map(|change| [change.before.as_ref(), change.after.as_ref()])
                .flatten()
                .map(|state| state.path.clone())
                .collect();
            Candidate {
                id: resolved.record_id().as_str().to_string(),
                // Explicit immutable selection has no mutable arrival ordering.
                seq: 0,
                changed: changed.into_iter().collect(),
                brief: resolved.brief().map(|brief| CandidateBrief {
                    tokens: brief.token_count(),
                    scope_refs: brief
                        .decisions
                        .iter()
                        .map(|d| d.scope_ref.clone())
                        .collect(),
                }),
                visible: true,
            }
        })
        .collect();
    let selection = select(
        &SelectionQuery {
            scope: scope.clone(),
            has_source: query.source.is_some(),
            analysis,
            budget: query.budget,
            unreadable: Vec::new(),
            related_truncated,
            candidates_truncated: false,
        },
        &candidates,
    );
    let mut query_fields = vec![
        ("profile", text(REVISION_CONTEXT_PROFILE)),
        ("project", text(binding.project_id().as_str())),
        ("descriptor", text(binding.descriptor_record_id().as_str())),
        (
            "descriptor_object",
            text(&binding.descriptor_object().hex()),
        ),
        (
            "scope",
            Value::Array(scope.iter().map(|path| path_value(path)).collect()),
        ),
        (
            "analysis",
            Value::Array(
                query
                    .analysis
                    .iter()
                    .map(|e| text(e.to_record().1.as_str()))
                    .collect(),
            ),
        ),
        (
            "budget",
            object(vec![
                ("max_items", integer(query.budget.max_items)),
                ("max_brief_tokens", integer(query.budget.max_brief_tokens)),
                ("max_matched_paths", integer(query.budget.max_matched_paths)),
                ("max_bytes", integer(query.budget.max_bytes)),
            ]),
        ),
        (
            "pins",
            Value::Array(
                ordered
                    .values()
                    .map(|pin| {
                        object(vec![
                            ("contribution", text(pin.contribution_id.as_str())),
                            ("revision", text(pin.revision_record_id.as_str())),
                            ("object", text(&pin.object_digest.hex())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    if let Some(source) = &query.source {
        query_fields.push(("source", text(source.as_str())));
    }
    let query_value = object(query_fields);
    let cache_inputs = object(vec![
        ("query", query_value.clone()),
        ("reader", text(&reader)),
        ("visibility_epoch", text(&epoch.to_string())),
        ("revocation_serial", Value::Integer(revocation.serial)),
        (
            "has_revocation_timestamp",
            Value::Bool(revocation.timestamp.is_some()),
        ),
        (
            "revocation_timestamp",
            text(revocation.timestamp.as_deref().unwrap_or("")),
        ),
        (
            "briefs",
            Value::Array(
                resolved
                    .iter()
                    .filter_map(|r| r.brief_digest())
                    .map(|digest| text(&digest.hex()))
                    .collect(),
            ),
        ),
    ]);
    let cache_key = format!(
        "sha256:{}",
        hex(&Sha256::digest(cache_inputs.to_canonical_bytes()))
    );
    let context = encode_context(
        query,
        visibility,
        &query_value,
        &cache_key,
        &resolved,
        selection,
    )?;
    transaction.commit().map_err(ContextError::from)?;
    if visibility.name() != reader
        || visibility.epoch() != epoch
        || reader_revocation(store.read_connection(), &reader).map_err(ContextError::from)?
            != revocation
        || resolved
            .iter()
            .any(|r| !visibility.visible(r.capture_record_id().as_str()))
    {
        return Err(RevisionContextError::VisibilityChanged);
    }
    Ok(context)
}
