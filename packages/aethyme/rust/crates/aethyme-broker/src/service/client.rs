//! Explicit repository-verified client. Refusals never trigger local execution.

use super::job_protocol::{self as wire, Method, Reply, Status};
use super::jobs::{JobOperation, JobState};
use super::{job_runtime, transport};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod connection;
mod deadlines;
mod results;

pub(crate) use deadlines::deadline_remaining;
#[cfg(test)]
use deadlines::deadline_remaining_at;
pub(crate) use results::read_result;
use results::validate_status;

pub(crate) struct Client {
    directory: PathBuf,
    repository_key: String,
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn accepted(response: wire::Response) -> io::Result<Reply> {
    response.result.map_err(|error| {
        io::Error::other(format!(
            "shared service {:?}: {}",
            error.code, error.message
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_deadline_is_future_bounded_and_overflow_safe() {
        assert_eq!(
            deadline_remaining_at(100, 101).unwrap(),
            Duration::from_millis(1)
        );
        assert_eq!(
            deadline_remaining_at(100, 1_800_100).unwrap(),
            Duration::from_secs(1800)
        );
        for (now, deadline) in [
            (100, 100),
            (100, 99),
            (100, 1_800_101),
            (i64::MIN, i64::MAX),
        ] {
            assert_eq!(
                deadline_remaining_at(now, deadline).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn result_reader_preserves_json_and_checks_every_chunk_boundary() {
        let bytes = ["{\"future\":", "\"é\"}"];
        let mut calls = 0;
        let value = read_result(
            |method| {
                let Method::ResultChunk { job_id, offset } = method else {
                    panic!("unexpected method")
                };
                assert_eq!(job_id, 7);
                assert_eq!(
                    offset,
                    bytes[..calls].iter().map(|part| part.len()).sum::<usize>()
                );
                let data = bytes[calls].to_owned();
                calls += 1;
                Ok(Reply::ResultChunk {
                    job_id,
                    offset,
                    next_offset: offset + data.len(),
                    complete: calls == 2,
                    data,
                })
            },
            7,
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(value, serde_json::json!({"future": "é"}));
        for reply in [
            Reply::ResultChunk {
                job_id: 8,
                offset: 0,
                next_offset: 2,
                complete: true,
                data: "{}".into(),
            },
            Reply::ResultChunk {
                job_id: 7,
                offset: 1,
                next_offset: 3,
                complete: true,
                data: "{}".into(),
            },
            Reply::ResultChunk {
                job_id: 7,
                offset: 0,
                next_offset: 1,
                complete: true,
                data: "{}".into(),
            },
            Reply::ResultChunk {
                job_id: 7,
                offset: 0,
                next_offset: 0,
                complete: false,
                data: String::new(),
            },
            Reply::ResultChunk {
                job_id: 7,
                offset: 0,
                next_offset: wire::RESULT_CHUNK_BYTES + 1,
                complete: true,
                data: "x".repeat(wire::RESULT_CHUNK_BYTES + 1),
            },
        ] {
            assert_eq!(
                read_result(|_| Ok(reply.clone()), 7).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
