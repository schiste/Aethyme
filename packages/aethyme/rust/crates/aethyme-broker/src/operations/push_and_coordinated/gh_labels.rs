//! Labels a gh command requests.

use super::*;

pub(super) fn should_invalidate_open_pr_listing(
    provider: OperationProvider,
    args: &[String],
    status: OperationStatus,
) -> bool {
    provider == OperationProvider::Github
        && matches!(
            status,
            OperationStatus::Succeeded | OperationStatus::OutcomeUnknown
        )
        && gh_pr_topology_write(args)
}

/// Every value a repeatable `gh` flag carries, in either spelling.
///
/// A spelling this does not recognise -- `pflag` also accepts the attached
/// shorthand `-lbug` -- yields no value, and every caller is written so that no
/// value means "behave as if this check did not exist". Missing a label is
/// then the status quo `gh` already reports; inventing one would refuse a
/// command that was going to work.
pub(super) fn gh_flag_values<'a>(
    args: &'a [String],
    long: &str,
    short: Option<&str>,
) -> Vec<&'a str> {
    let long_assigned = format!("{long}=");
    let short_assigned = short.map(|short| format!("{short}="));
    let mut values = Vec::new();
    let mut pending = false;
    for arg in args {
        if pending {
            values.push(arg.as_str());
            pending = false;
        } else if arg == long || short.is_some_and(|short| arg == short) {
            pending = true;
        } else if let Some(value) = arg.strip_prefix(&long_assigned) {
            values.push(value);
        } else if let Some(value) = short_assigned
            .as_deref()
            .and_then(|prefix| arg.strip_prefix(prefix))
        {
            values.push(value);
        }
    }
    values
}

/// `gh` flags whose value must already name a label in the repository.
const GH_LABEL_FLAGS: &[(&str, Option<&str>)] = &[
    ("--label", Some("-l")),
    ("--add-label", None),
    ("--remove-label", None),
];

/// How many label names a refusal spells out before summarising the rest.
pub(super) const LABEL_VOCABULARY_PREVIEW: usize = 40;

/// The labels a `gh` write asks GitHub to resolve by name.
///
/// `gh` resolves these against the repository *before* it creates anything and
/// refuses the whole command when one is unknown, so the vocabulary is a
/// precondition of the write rather than a part of it that could half-apply
/// (#184). Reads are excluded by the caller for a different reason: `--label`
/// on `issue list` is a filter, where an unknown name returns nothing instead
/// of failing.
///
/// One flag may carry several names -- `gh` parses these as comma-separated
/// lists -- and may be repeated.
pub(super) fn gh_requested_labels(args: &[String]) -> Vec<String> {
    if !matches!(
        gh_subcommand(args),
        Some(("issue" | "pr", "create" | "edit"))
    ) {
        return Vec::new();
    }
    let mut labels: Vec<String> = Vec::new();
    for (long, short) in GH_LABEL_FLAGS {
        for value in gh_flag_values(args, long, *short) {
            for name in value.split(',') {
                let name = name.trim();
                if !name.is_empty() && !labels.iter().any(|seen| seen == name) {
                    labels.push(name.to_string());
                }
            }
        }
    }
    labels
}

/// The repository's label vocabulary, or `None` when it cannot be read.
///
/// Unreadable is not empty, and neither is a refusal. A machine that is
/// offline, unauthenticated or rate-limited may still be one where the write
/// itself would work, and turning that into "unknown label" would refuse valid
/// commands for a reason that has nothing to do with labels. The caller
/// degrades to the behaviour that existed before this check -- `gh` reports the
/// unknown name itself -- and the reconciliation below then says whether
/// anything was created.
pub(super) fn github_label_vocabulary(repository: &str, cwd: &Path) -> Option<Vec<String>> {
    let output = provider_command(OperationProvider::Github)
        .args([
            "label", "list", "--repo", repository, "--limit", "500", "--json", "name",
        ])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(
        parsed
            .as_array()?
            .iter()
            .filter_map(|label| label["name"].as_str().map(str::to_string))
            .collect(),
    )
}
