//! The check made before environment commands run.

use std::path::{Path, PathBuf};

use super::super::{BrokerOpError, read_record, record_path_for_host_state, trust_command};
use super::{Unit, policy};
use crate::environments::compile::CompiledComponent;
use crate::git::{GitError, GitRepo};

/// Why nothing was run. `code` is a stable reason code.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct ApprovalRefusal {
    pub code: &'static str,
    pub message: String,
    pub next_action: String,
}

impl ApprovalRefusal {
    fn unreadable(detail: impl std::fmt::Display) -> Self {
        Self {
            code: "environment_approval_policy_unreadable",
            message: format!(
                "cannot tell whether these environment commands may run \
                 (`[environments] require_approval`), so nothing was run: {detail}"
            ),
            next_action: "fix the cause, then retry".into(),
        }
    }
}

/// Refuse unless every component may run. Nothing is read from the trust
/// record unless the repository requires approval.
///
/// `checkout` is the tree whose configuration may add the requirement and
/// that the approval command names; `main_root` stands in when the checkout
/// cannot be opened. Outside a Git repository nothing can require it.
pub(crate) fn require(
    host_state_dir: Option<&Path>,
    main_root: Option<&Path>,
    checkout: &Path,
    components: &[CompiledComponent],
) -> Result<(), ApprovalRefusal> {
    let units: Vec<Unit> = components
        .iter()
        .filter_map(|component| Unit::of(component).map(|(unit, _)| unit))
        .collect();
    if units.is_empty() {
        return Ok(());
    }
    let policy_span = crate::phase_telemetry::span("env_approval.policy");
    let Some(repo) = repository(checkout, main_root)? else {
        return Ok(());
    };
    let main_root = repo.main_root().map_err(ApprovalRefusal::unreadable)?;
    let set_in =
        policy::required(&repo, &main_root, checkout).map_err(ApprovalRefusal::unreadable)?;
    drop(policy_span);
    let Some(set_in) = set_in else {
        return Ok(());
    };
    let _span = crate::phase_telemetry::span("env_approval.record");
    let host_state_dir = host_state_dir
        .ok_or_else(|| ApprovalRefusal::unreadable("the host state directory is unavailable"))?;
    let approved = record_path_for_host_state(&main_root, host_state_dir)
        .and_then(|base| record_file(base, &main_root, &repo))
        .and_then(|path| read_record(&path))
        .map_err(ApprovalRefusal::unreadable)?
        .map(|record| record.environment_commands)
        .unwrap_or_default();
    let differences: Vec<String> = units
        .iter()
        .filter_map(|unit| unit.difference(&approved))
        .collect();
    if differences.is_empty() {
        return Ok(());
    }
    let command = trust_command(if checkout.join(".git").exists() {
        checkout
    } else {
        &main_root
    });
    Err(ApprovalRefusal {
        code: "environment_commands_not_approved",
        message: format!(
            "`[environments] require_approval = true` ({set_in}) and these environment \
             commands are not approved on this machine: {}. Nothing was run. Approve them \
             in a terminal: {command}",
            differences.join("; ")
        ),
        next_action: format!("run `{command}` in a terminal"),
    })
}

/// The repository Git finds from the checkout, else from `main_root`. `None`
/// only when Git says neither is in one.
fn repository(
    checkout: &Path,
    main_root: Option<&Path>,
) -> Result<Option<GitRepo>, ApprovalRefusal> {
    let mut failure = None;
    for path in std::iter::once(checkout).chain(main_root) {
        match GitRepo::discover(path) {
            Ok(repo) => return Ok(Some(repo)),
            Err(GitError::NotARepository { .. }) => {}
            Err(error) => failure = Some(error),
        }
    }
    failure.map_or(Ok(None), |error| Err(ApprovalRefusal::unreadable(error)))
}

/// Where environment approvals live: beside `base`, keyed by the Git common
/// directory, so two clones never share one. For an ordinary clone this is
/// `base` itself, the gate record.
pub(super) fn record_file(
    base: PathBuf,
    main_root: &Path,
    repo: &GitRepo,
) -> Result<PathBuf, BrokerOpError> {
    let common = repo.git_common_dir()?;
    let key = crate::host_state::repository_key(main_root, Some(&common));
    Ok(base.with_file_name(format!("{key}.json")))
}
