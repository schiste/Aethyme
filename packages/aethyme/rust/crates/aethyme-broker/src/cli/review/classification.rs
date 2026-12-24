//! Classifying a change.

use super::*;

/// Classify the change between `base` and `HEAD` in `change_root`.
///
/// `policy_root` is where the policy and the consumer inventory are read,
/// matching where the review policies come from.
pub(in super::super) fn classify_local_change(
    change_root: &Path,
    policy_root: &Path,
    base: &str,
    facts: &crate::ChangeFacts,
    provenance_known: bool,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> Result<crate::ChangeClassification, UsageError> {
    let range = format!("{base}...HEAD");
    let files = crate::parse_numstat_z(&git_output(
        change_root,
        &["diff", "--numstat", "-z", "--no-color", &range],
    )?);
    let diff = git_output(
        change_root,
        &["diff", "--no-color", "--no-ext-diff", &range],
    )
    .ok()
    .map(|text| text.lines().map(String::from).collect::<Vec<_>>());
    // Generated-file attributes come from the base, never the change itself.
    // A local numstat is the whole change.
    Ok(classify_with(
        policy_root,
        base,
        files,
        true,
        diff,
        facts,
        provenance_known,
        policy,
        labels,
    ))
}

/// Classify a pull request from what the provider reports.
///
/// The diff text comes from `gh pr diff`; when it cannot be read the contract
/// scan is reported unknown rather than clean. `diff` is
/// [`read_pull_request_diff`]'s answer, read by the caller alongside its other
/// provider reads.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn classify_provider_change(
    policy_root: &Path,
    base_commit: Option<&str>,
    files: Vec<crate::ChangedFile>,
    files_complete: bool,
    diff: Option<Vec<String>>,
    provenance_known: bool,
    facts: &crate::ChangeFacts,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> crate::ChangeClassification {
    // Generated-file attributes come from the pull request's base commit;
    // without it the attributes are unknown and every file counts.
    classify_with(
        policy_root,
        base_commit.unwrap_or_default(),
        files,
        files_complete,
        diff,
        facts,
        provenance_known,
        policy,
        labels,
    )
}

#[allow(clippy::too_many_arguments)]
fn classify_with(
    policy_root: &Path,
    attributes_base: &str,
    files: Vec<crate::ChangedFile>,
    files_complete: bool,
    diff: Option<Vec<String>>,
    facts: &crate::ChangeFacts,
    provenance_known: bool,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> crate::ChangeClassification {
    let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let extra_signal_paths = diff.as_deref().map(diff_paths).unwrap_or_default();
    // A configured inventory that is missing means the scan cannot run; only
    // the default one may be absent, meaning nothing is tracked.
    let inventory_missing =
        policy.contract_doc_configured && !policy_root.join(&policy.contract_doc).is_file();
    let contract_symbols = diff.filter(|_| !inventory_missing).and_then(|lines| {
        crate::contract_check::touched_symbols_for_classification(
            policy_root,
            &policy.contract_doc,
            &lines,
        )
        .ok()
    });
    crate::classify_change(
        policy,
        &crate::ChangeInputs {
            generated: crate::linguist_generated_paths(policy_root, attributes_base, &paths),
            files,
            contract_symbols,
            from_fork: facts.from_fork,
            first_time_contributor: facts.first_time_contributor,
            authored_by_model: facts.authored_by_model.is_some(),
            provenance_known,
            files_complete,
            extra_signal_paths,
            declared_risk: facts.classification.risk.clone(),
            boundary_evidence: crate::BoundaryEvidence {
                labels: labels.to_vec(),
                trailer_reason: facts.classification.boundary_exempt.clone(),
            },
        },
    )
}

/// Every path a unified diff names on either side: rename and copy sources
/// and the `---`/`+++` headers, so a path the change moves away from still
/// reaches the path-based signals.
fn diff_paths(lines: &[String]) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    for line in lines {
        let path = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("rename to "))
            .or_else(|| line.strip_prefix("copy from "))
            .or_else(|| line.strip_prefix("--- a/"))
            .or_else(|| line.strip_prefix("+++ b/"));
        if let Some(path) = path {
            paths.insert(path.trim_end().to_string());
        }
    }
    paths.into_iter().collect()
}
