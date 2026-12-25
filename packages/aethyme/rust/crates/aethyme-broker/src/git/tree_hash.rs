//! The hash of a checkout's working tree.

use super::*;

mod counters;
mod entry;
mod quiescence;
mod seed_config;
mod seed_index;
mod seed_repair;
mod seeded;

use counters::{count_nul_records, index_entry_count, record_tree_hash_files};
pub(crate) use seed_config::SeedFallback;
use seed_config::{SEEDED_GIT_CONFIG, SeededGit, TREE_HASH_SEED_ENV};
pub(crate) use seed_index::{copy_index_with_its_timestamp, filesystem_keeps_ctime_and_inode};
pub(super) use seed_repair::attributes_convert_content;
use seed_repair::repair_staged_entries;
