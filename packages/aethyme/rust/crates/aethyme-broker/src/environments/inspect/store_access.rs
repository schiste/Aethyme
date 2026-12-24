//! Reading the environment store and supervisor state.

use crate::environments::cli::{Failure, environment_failure};
use crate::environments::logs::environments_directory;
use crate::environments::store::{EnvironmentStore, StoreError};
use crate::environments::supervisor::{self, SupervisorStatus};
use crate::exit_status;

pub(super) fn store_failure(error: StoreError) -> Failure {
    match error {
        StoreError::NotFound(id) => Failure {
            code: "not_found",
            message: format!("no environment {id}"),
            next_action: "run `aethyme env list --all` to see recorded environments".into(),
            exit: exit_status::REFUSED,
        },
        StoreError::Ambiguous(prefix) => Failure {
            code: "ambiguous_id",
            message: format!("{prefix:?} matches more than one environment"),
            next_action: "pass more characters of the id".into(),
            exit: exit_status::USAGE,
        },
        StoreError::SchemaTooNew { .. } => Failure {
            code: "schema_too_new",
            message: error.to_string(),
            next_action: "upgrade aethyme (`aethyme self-update`)".into(),
            exit: exit_status::ENVIRONMENT,
        },
        other => environment_failure(other.to_string()),
    }
}

pub(super) fn root() -> Result<std::path::PathBuf, Failure> {
    environments_directory().ok_or_else(|| Failure {
        code: "host_state_unavailable",
        message: "host state directory is unavailable".into(),
        next_action: "set AETHYME_HOST_STATE_DIR or HOME".into(),
        exit: exit_status::ENVIRONMENT,
    })
}

pub(super) fn read_store() -> Result<Option<EnvironmentStore>, Failure> {
    EnvironmentStore::open_default_read_only().map_err(store_failure)
}

pub(super) fn supervisor_status() -> Result<SupervisorStatus, Failure> {
    Ok(supervisor::status(&root()?))
}
