//! `aethyme env`, driven through the built CLI against a fake `docker`. For
//! the verbs that start, stop or remove something: what is refused, what a
//! failure leaves behind, and that only what an environment recorded is
//! touched. For the rest: what they print.

#![cfg(unix)]

#[path = "env_ops_cli/builds.rs"]
mod builds;
#[path = "env_ops_cli/commands.rs"]
mod commands;
#[path = "env_ops_cli/containers.rs"]
mod containers;
#[path = "env_ops_cli/failures.rs"]
mod failures;
#[path = "env_ops_cli/fixture.rs"]
mod fixture;
#[path = "env_ops_cli/refusals.rs"]
mod refusals;
#[path = "env_ops_cli/reports.rs"]
mod reports;
#[path = "env_ops_cli/shared.rs"]
mod shared;
