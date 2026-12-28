//! `aethyme env` verbs that start, stop or remove something, driven through
//! the built CLI against a fake `docker`: what is refused, what a failure
//! leaves behind, and that only what an environment recorded is touched.

#![cfg(unix)]

#[path = "env_ops_cli/commands.rs"]
mod commands;
#[path = "env_ops_cli/failures.rs"]
mod failures;
#[path = "env_ops_cli/fixture.rs"]
mod fixture;
#[path = "env_ops_cli/refusals.rs"]
mod refusals;
#[path = "env_ops_cli/shared.rs"]
mod shared;
