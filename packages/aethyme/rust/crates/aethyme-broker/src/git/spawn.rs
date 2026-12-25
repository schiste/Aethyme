//! Building a Git child process.

use super::*;

mod command;
mod subcommands;

pub(crate) use command::{git_command, prepare_git_child_io};
pub(super) use subcommands::git_subcommand_transfers;
pub(crate) use subcommands::{git_subcommand_is_read_only, git_subcommand_key};
