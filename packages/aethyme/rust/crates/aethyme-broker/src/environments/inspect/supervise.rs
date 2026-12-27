//! The supervise command.

use super::{root, store_failure, supervisor_line};
use crate::environments::cli::{Failure, Options, Output, SUPERVISE_SCHEMA, environment_failure};
use crate::environments::store::default_store_path;
use crate::environments::supervisor::{self, StoreWatch, SupervisorConfig};
use crate::exit_status;
use serde_json::json;

pub(in crate::environments) fn run_supervise(options: &Options) -> Result<Output, Failure> {
    let root = root()?;
    if options.ensure {
        let executable = std::env::current_exe()
            .map_err(|error| environment_failure(format!("current executable: {error}")))?;
        let status = supervisor::ensure_running(&root, &executable)
            .map_err(|error| environment_failure(format!("start supervisor: {error}")))?;
        let text = supervisor_line(&status);
        let value = json!({ "schema": SUPERVISE_SCHEMA, "supervisor": status });
        return Ok((value, text, exit_status::SUCCESS));
    }
    let store_path = default_store_path().map_err(store_failure)?;
    // Detached (started by `ensure`, stdout on the log): timestamp and
    // throttle everything this process prints (#1521). In a terminal the
    // output stays where the operator is looking.
    #[cfg(unix)]
    let _stamped = (!std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .then(|| super::super::supervisor_log::stamp_output(&root.join(supervisor::SUPERVISOR_LOG)))
        .transpose()
        .map_err(|error| environment_failure(format!("supervisor log: {error}")))?;
    supervisor::install_signal_handlers()
        .map_err(|error| environment_failure(format!("supervisor signals: {error}")))?;
    let config = SupervisorConfig::new(root);
    let lifecycle = super::super::operate::LifecycleWork {
        watch: StoreWatch { store_path },
        proxy_started: false,
        last_sample: None,
        shared_sync: None,
        last_budget_outcomes: None,
        budget_outcomes: None,
        last_prebuild: None,
        prebuild: None,
    };
    // The supervisor is the host's one background process: every service
    // that must outlive a command is hosted here.
    let mut services: Vec<Box<dyn supervisor::SupervisorWork>> = vec![Box::new(lifecycle)];
    #[cfg(unix)]
    if let Some(directory) = crate::worktree_watch::directory() {
        services.push(Box::new(crate::worktree_watch::WorktreeWatchService::new(
            directory,
        )));
    }
    let mut work = supervisor::Services(services);
    let reason = supervisor::run(&config, &mut work, &|| false)
        .map_err(|error| environment_failure(format!("supervisor: {error}")))?;
    if reason == supervisor::ExitReason::Replaced {
        // Stop the services first: the successor needs what they hold (the
        // worktree watcher's lock) from its first tick. Started while this
        // process still held it, the 0.8.75 successor ran without a watcher
        // for over a minute.
        drop(work);
        // The record is withdrawn and the lock released, so this starts the
        // new build. A failure leaves no supervisor, which the next command
        // that needs one repairs; it is still said in the log.
        if let Some(executable) = &config.executable {
            match supervisor::ensure_running(&config.root, executable) {
                Ok(successor) => eprintln!("aethyme env supervisor: {}", successor.describe()),
                Err(error) => {
                    eprintln!("aethyme env supervisor: successor did not start: {error}")
                }
            }
        }
    }
    let value = json!({ "schema": SUPERVISE_SCHEMA, "exit_reason": reason });
    Ok((
        value,
        format!("supervisor exited: {reason:?}\n"),
        exit_status::SUCCESS,
    ))
}
