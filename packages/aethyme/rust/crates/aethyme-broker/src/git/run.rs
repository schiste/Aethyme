//! Running a Git child and collecting what it prints.

use super::*;

mod batch_check_input;
mod batch_input;
mod bytes;
mod output_limit;
mod private_index;
mod process_output;
mod text;

pub(super) use batch_check_input::{
    checked_git_batch_check_input_len, git_batch_check_input, git_batch_input_error,
};
use batch_input::{GIT_BATCH_INPUT_CHUNK_BYTES, append_git_batch_bytes};
pub(super) use batch_input::{GitBatchInputError, git_batch_input};
pub(super) use bytes::{run_git_bytes, run_git_bytes_with_stdin};
pub(crate) use output_limit::run_git_process_output_limited;
use private_index::run_git_inner;
pub(super) use private_index::{
    run_git_bytes_with_index_for_tree_hash, run_git_with_index_for_tree_hash,
};
use process_output::run_git_command_output;
pub(super) use process_output::run_git_process_output;
#[cfg(unix)]
pub(super) use process_output::run_git_process_output_in_owned_group;
pub(super) use text::{run_git, run_git_command, run_git_own_bound, run_git_with_index};
