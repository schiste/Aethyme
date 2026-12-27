//! Applying one path of one contribution.

use super::*;

/// Apply one contribution's change to one path: `Ok(Ok(new entry or
/// removal))`, `Ok(Err(reason))` for a conflict.
pub(super) fn apply_path(
    reader: &mut Reader<'_>,
    merger: PathMerge<'_, '_>,
    base: Option<Entry>,
    current: Option<Entry>,
    result: Option<Entry>,
    usage: &mut BudgetUsage,
    request: &CompositionRequest,
) -> Result<Result<Result<Option<Entry>, ConflictReason>, Refused>, ComposeError> {
    if current == result {
        return Ok(Ok(Ok(current)));
    }
    if current == base {
        return Ok(Ok(Ok(result)));
    }
    let (Some(base), Some(current), Some(result)) = (base, current, result) else {
        let reason = if base.is_none() {
            ConflictReason::AddAdd
        } else {
            ConflictReason::DeleteModify
        };
        return Ok(Ok(Err(reason)));
    };
    let kind = if current.0 == base.0 {
        result.0
    } else if result.0 == base.0 || result.0 == current.0 {
        current.0
    } else {
        return Ok(Ok(Err(ConflictReason::Mode)));
    };
    if current.1 == base.1 {
        return Ok(Ok(Ok(Some((kind, result.1)))));
    }
    if result.1 == base.1 || result.1 == current.1 {
        return Ok(Ok(Ok(Some((kind, current.1)))));
    }
    if [base.0, current.0, result.0].contains(&EntryKind::Symlink) {
        return Ok(Ok(Err(ConflictReason::Binary)));
    }
    let base_text = reader.blob(&base.1)?;
    let current_text = reader.blob(&current.1)?;
    let result_text = reader.blob(&result.1)?;
    if let Err(refusal) = reader.within(usage, request) {
        return Ok(Err(refusal));
    }
    if [&base_text, &current_text, &result_text]
        .iter()
        .any(|text| is_binary(text))
    {
        return Ok(Ok(Err(ConflictReason::Binary)));
    }
    if deletes_a_twin(&base_text, &current_text) || deletes_a_twin(&base_text, &result_text) {
        return Ok(Ok(Err(ConflictReason::AmbiguousAnchor)));
    }
    let moved = moves_a_block(&base_text, &current_text) || moves_a_block(&base_text, &result_text);
    let html_engine = merger
        .profile
        .engine
        .filter(|_| structural::supports(merger.path));
    if moved && html_engine.is_none() {
        return Ok(Ok(Err(ConflictReason::MovedBlock)));
    }
    usage.merges += 1;
    if usage.merges > request.budget.max_merges {
        return Ok(Err(refused(
            Refusal::BudgetExhausted,
            format!(
                "{} line merges, over the budget of {}",
                usage.merges, request.budget.max_merges
            ),
        )));
    }
    let merged = if let Some(engine) = html_engine {
        let merged = match engine.merge(merger.path, &base_text, &current_text, &result_text) {
            Ok(merged) => merged,
            Err(ComposeError::EngineBudget(detail)) => {
                return Ok(Err(refused(Refusal::BudgetExhausted, detail)));
            }
            Err(error) => return Err(error),
        };
        let observed_structural = matches!(
            merged.observation.method,
            MergeMethod::StructuredResolution | MergeMethod::FullyStructured
        );
        let retained_diagnostics: usize = merger
            .profile
            .observations
            .iter()
            .map(|observation| observation.diagnostic.len())
            .sum();
        if retained_diagnostics.saturating_add(merged.observation.diagnostic.len())
            > 16 * 1024 * 1024
        {
            return Ok(Err(refused(
                Refusal::BudgetExhausted,
                "composition diagnostic allowance exhausted",
            )));
        }
        merger.profile.observations.push(merged.observation);
        if moved && !observed_structural {
            return Ok(Ok(Err(ConflictReason::MovedBlock)));
        }
        merged.bytes
    } else {
        merger.profile.text_merges += 1;
        match merge_file(
            merger.scratch,
            &base_text,
            &current_text,
            &result_text,
            merger.profile.engine.is_some(),
        ) {
            Ok(merged) => merged,
            Err(ComposeError::EngineBudget(detail)) => {
                return Ok(Err(refused(Refusal::BudgetExhausted, detail)));
            }
            Err(error) => return Err(error),
        }
    };
    let Some(merged) = merged else {
        return Ok(Ok(Err(ConflictReason::Content)));
    };
    let digest = reader.store_merged(&merged)?;
    Ok(Ok(Ok(Some((kind, digest)))))
}

/// Git's own test: a NUL in the first 8000 bytes.
pub(super) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|byte| *byte == 0)
}
