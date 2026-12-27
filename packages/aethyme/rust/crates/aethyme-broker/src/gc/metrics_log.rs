//! Trimming the metrics log: reading it, finding each row's time, rewriting it.

use super::*;

mod file_reads;
mod key_types;
mod read_all;
mod rewrite;
mod rows;
mod shape;
mod size;
mod timestamp_types;

use file_reads::GC_METRICS_HEALTH_READ_LIMIT_BYTES;
#[cfg(test)]
pub(super) use file_reads::sha256_reader_until_with_clock;
pub(super) use file_reads::{
    GC_FILE_READ_CHUNK_BYTES, open_regular_file_nonblocking, sha256_file_until,
};
pub(super) use key_types::TimestampKey;
pub(super) use read_all::{read_all_until_with_clock, sha256};
pub(super) use rewrite::{MetricsRewrite, metrics_rewrite};
#[cfg(test)]
pub(super) use rows::leading_metric_row_timestamp;
pub(super) use rows::metric_row_verdict;
pub(super) use shape::JsonShape;
#[cfg(test)]
pub(super) use shape::metric_row_timestamp;
#[cfg(test)]
pub(super) use size::retained_metric_bytes;
pub(super) use size::{repo_relative, retained_metric_bytes_until};
pub(super) use timestamp_types::{AnyJsonValue, TimestampValue, validated_metric_row_timestamp};
