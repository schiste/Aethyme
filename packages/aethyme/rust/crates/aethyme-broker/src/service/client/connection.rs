//! Connecting to the service and sending requests.

use super::*;

impl Client {
    pub(crate) fn connect(directory: &Path, repository: &Path) -> io::Result<Self> {
        // Reuse the worker's snapshot-only owner validation. A remote key by
        // itself cannot establish ownership of the independently selected repo.
        let expected = job_runtime::selected_repository_identity(repository)?;
        let reply = accepted(transport::scoped_job_request(
            directory,
            &expected.key,
            Method::Repository {},
        )?)?;
        if reply
            != (Reply::Repository {
                identity: expected.clone(),
            })
        {
            return Err(invalid(
                "shared service returned a different repository owner",
            ));
        }
        Ok(Self {
            directory: directory.into(),
            repository_key: expected.key,
        })
    }

    fn request(&self, method: Method) -> io::Result<Reply> {
        accepted(transport::scoped_job_request(
            &self.directory,
            &self.repository_key,
            method,
        )?)
    }

    pub(crate) fn gc_plan(
        &self,
        request_key: &str,
        deadline_ms: i64,
        include_active_gate_cache: bool,
        full_scan: bool,
    ) -> io::Result<(crate::GcPlan, serde_json::Value)> {
        let remaining = deadline_remaining(deadline_ms)?;
        let deadline = Instant::now() + remaining;
        let operation = JobOperation::GcPlan {
            include_active_gate_cache,
            full_scan,
        };
        let reply = self.request(Method::Submit {
            idempotency_key: request_key.into(),
            operation: operation.clone(),
            deadline_ms,
        }).map_err(|error| io::Error::new(error.kind(), format!(
            "{error}; submission outcome may be unknown; retain --request-key {request_key:?} and --deadline-ms {deadline_ms}, and use service lookup before creating new work"
        )))?;
        let Reply::Submitted { mut job, .. } = reply else {
            return Err(invalid("unexpected shared submission reply"));
        };
        let job_id = job.id;
        loop {
            validate_status(&job, job_id, &operation, deadline_ms)?;
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "shared planning wait expired; the durable job was not cancelled; lookup the same request key",
                ));
            }
            match job.state {
                JobState::Succeeded => {
                    if job.completion != Some(wire::Completion::Succeeded {}) {
                        return Err(invalid("shared job has inconsistent completion"));
                    }
                    let result = read_result(
                        |method| {
                            if Instant::now() >= deadline {
                                return Err(io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "shared result deadline expired",
                                ));
                            }
                            self.request(method)
                        },
                        job_id,
                    )?;
                    let plan = serde_json::from_value(result.clone()).map_err(invalid)?;
                    return Ok((plan, result));
                }
                JobState::Queued | JobState::Running => {}
                state => {
                    return Err(io::Error::other(format!(
                        "shared planning job {job_id} stopped as {state:?}: {:?}; no local execution was attempted",
                        job.completion
                    )));
                }
            }
            std::thread::sleep(
                Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())),
            );
            if Instant::now() >= deadline {
                continue;
            }
            let Reply::Status { job: next } = self.request(Method::Status { job_id })? else {
                return Err(invalid("unexpected shared status reply"));
            };
            job = next;
        }
    }
}
