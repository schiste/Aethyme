//! Branches, refs and configuration values.

use super::*;

mod ancestor_checked;
mod ancestry;
mod configuration;
mod current;
mod description;
mod local_branches;
mod origin_head;
mod remote_branches;
mod remotes;
mod resolve;
mod targets;
mod upstream;

pub use configuration::ConfigEntry;
