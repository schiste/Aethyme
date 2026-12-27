//! Listing what a create may have made.

use super::*;

/// One page of `gh <collection> list`, newest first.
pub(super) fn github_list_within(
    collection: &str,
    repository: &str,
    fields: &[&str],
    limit: usize,
    cwd: &Path,
    deadline: AdmissionDeadline,
    stage: &str,
) -> Result<Option<Vec<serde_json::Value>>, BrokerOpError> {
    let limit = limit.to_string();
    let fields = fields.join(",");
    let mut command = provider_command(OperationProvider::Github);
    command
        .args([
            collection, "list", "--repo", repository, "--state", "all", "--limit", &limit,
            "--json", &fields,
        ])
        .current_dir(cwd);
    let output = output_within(command, deadline, repository, stage, None)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(parse_github_listing(
        &output.stdout,
        output.stdout_truncated,
    ))
}

pub(super) fn parse_github_listing(
    stdout: &[u8],
    stdout_truncated: bool,
) -> Option<Vec<serde_json::Value>> {
    if stdout_truncated {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    parsed.as_array().cloned()
}

/// Record the number the repository stands at before a create runs.
///
/// Costs one listing, and only for a create whose result could be recognised
/// at all. Taking it afterwards would be worthless: the whole question is
/// which numbers are new.
pub(super) fn observe_create_watermark(
    planning: &mut CreatePlanning,
    repository: &str,
    cwd: &Path,
    deadline: AdmissionDeadline,
) -> Result<(), BrokerOpError> {
    let CreatePlanning::Planned(plan) = planning else {
        return Ok(());
    };
    plan.watermark = github_list_within(
        &plan.collection,
        repository,
        &["number"],
        1,
        cwd,
        deadline,
        "observing GitHub create watermark",
    )?
    .map(|listed| {
        // A repository with nothing in the collection yet has no number, and 0
        // is below every number GitHub assigns.
        listed
            .first()
            .and_then(|entry| entry["number"].as_i64())
            .unwrap_or(0)
    });
    Ok(())
}
