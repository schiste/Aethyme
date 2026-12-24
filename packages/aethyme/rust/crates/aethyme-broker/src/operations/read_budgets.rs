//! Budgets of read operations.

use super::*;

/// A read whose length is the point, so the automatic default budget must
/// not cut it: following a run or checks until they finish, streaming a run's
/// log, downloading artifacts, or paginating an API list. Caller-selected
/// bounds such as `--queue-timeout` and `--no-wait` still apply (#555).
pub(crate) fn is_long_running_read(provider: OperationProvider, args: &[String]) -> bool {
    if provider != OperationProvider::Github {
        return false;
    }
    let command = args.first().map(String::as_str);
    let action = args.get(1).map(String::as_str);
    let watches = action == Some("watch") || has_any(args, &["--watch", "-w"]);
    let streams_log = command == Some("run")
        && action == Some("view")
        && has_any(args, &["--log", "--log-failed"]);
    let downloads = action == Some("download");
    let paginates = command == Some("api") && has_any(args, &["--paginate"]);
    watches || streams_log || downloads || paginates
}

pub(super) fn read_operation_budget(provider: OperationProvider) -> std::time::Duration {
    let default = match provider {
        OperationProvider::Git => GIT_READ_OPERATION_BUDGET,
        OperationProvider::Github => GITHUB_READ_OPERATION_BUDGET,
    };
    let configured = std::env::var("AETHYME_BROKER_READ_BUDGET_SECS").ok();
    read_operation_budget_from(configured.as_deref(), default)
}

pub(super) fn read_operation_budget_from(
    configured: Option<&str>,
    default: std::time::Duration,
) -> std::time::Duration {
    configured
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(default, std::time::Duration::from_secs)
}
