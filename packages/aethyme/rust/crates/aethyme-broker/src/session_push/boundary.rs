//! The size and import boundary of a session branch.

use super::*;

/// Measure a change against the trusted `[review] pr_size` policy (#239).
pub(super) fn measure_pr_size(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &crate::ChangeClassificationPolicy,
) -> Result<crate::PrSizeReport, String> {
    let output = crate::git::git_command()
        .current_dir(main_root)
        .args(["diff", "--numstat", "-z", &format!("{base_ref}...{head}")])
        .output()
        .map_err(|error| format!("could not run git diff: {error}"))?;
    if !output.status.success() {
        return Err(format!("git diff exited with {}", output.status));
    }
    let files = crate::parse_numstat_z(&String::from_utf8_lossy(&output.stdout));
    let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let inputs = crate::ChangeInputs {
        generated: crate::linguist_generated_paths(main_root, base_ref, &paths),
        files,
        ..Default::default()
    };
    let classification = crate::classify_change(policy, &inputs);
    Ok(crate::pr_size_report(policy, &classification).with_diff_totals(&inputs.files))
}

/// Measure a change against the trusted `[review.boundaries]` policy.
///
/// `Ok(None)` when the repository configured no boundaries. `labels` are the
/// pull request's labels when the caller has them; the commits' own
/// `Boundary-Exempt:` trailers are always read.
pub(crate) fn measure_boundary(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> Result<Option<crate::BoundaryFinding>, String> {
    if policy.boundaries.is_none() {
        return Ok(None);
    }
    let output = {
        let _span = crate::phase_telemetry::span("review_boundary_diff");
        crate::git::git_command()
            .current_dir(main_root)
            .args(["diff", "--numstat", "-z", &format!("{base_ref}...{head}")])
            .output()
            .map_err(|error| format!("could not run git diff: {error}"))?
    };
    if !output.status.success() {
        return Err(format!("git diff exited with {}", output.status));
    }
    let files = crate::parse_numstat_z(&String::from_utf8_lossy(&output.stdout));
    let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let evidence = boundary_evidence(main_root, base_ref, head, labels)?;
    let generated = {
        let _span = crate::phase_telemetry::span("review_boundary_attrs");
        crate::linguist_generated_paths(main_root, base_ref, &paths)
    };
    let inputs = crate::ChangeInputs {
        generated,
        files,
        // `git diff` lists the whole change.
        files_complete: true,
        boundary_evidence: evidence,
        ..Default::default()
    };
    Ok(crate::classify_change(policy, &inputs).boundary)
}

/// What exempts a change: the pull request's `labels` as the caller has them,
/// and the `Boundary-Exempt:` trailers of the commits between `base_ref` and `head`.
pub(super) fn boundary_evidence(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    labels: &[String],
) -> Result<crate::BoundaryEvidence, String> {
    let messages = {
        let _span = crate::phase_telemetry::span("review_boundary_evidence_log");
        crate::git::git_command()
            .current_dir(main_root)
            .args(["log", "--format=%B%x00", &format!("{base_ref}..{head}")])
            .output()
            .map_err(|error| format!("could not run git log: {error}"))?
    };
    if !messages.status.success() {
        return Err(format!("git log exited with {}", messages.status));
    }
    let declared = crate::CommitClassification::merge(
        String::from_utf8_lossy(&messages.stdout)
            .split('\0')
            .filter(|message| !message.trim().is_empty())
            .map(crate::parse_classification),
    );
    Ok(crate::BoundaryEvidence {
        labels: labels.to_vec(),
        trailer_reason: declared.boundary_exempt,
    })
}

/// The imports a change adds across a `[review.boundaries] forbid_imports`
/// direction, with the exemptions that apply.
///
/// `Ok(None)` when the repository forbids no imports. The graph question never
/// fails: an unavailable graph is a finding. `Err` is only the read of the
/// commits' exemption trailers.
pub(crate) fn measure_import_boundary(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &crate::ChangeClassificationPolicy,
    labels: &[String],
) -> Result<Option<crate::ImportBoundaryFinding>, String> {
    let Some(boundaries) = policy
        .boundaries
        .as_ref()
        .filter(|boundaries| !boundaries.forbid_imports.is_empty())
    else {
        return Ok(None);
    };
    let evidence = boundary_evidence(main_root, base_ref, head, labels)?;
    let finding = crate::import_boundaries::check_new_imports(
        main_root,
        base_ref,
        head,
        boundaries,
        None,
        crate::import_boundaries::IMPORT_CHECK_DEADLINE,
    );
    Ok(Some(finding.with_exemptions(boundaries, &evidence)))
}
