//! Answering job requests.

use super::*;

impl JobRuntime {
    pub(crate) fn handle_scoped(
        &self,
        method: &Method,
        repository_key: Option<&str>,
    ) -> Result<Reply, Error> {
        // This identity is immutable for the retained runtime capability.
        // Check every request, rather than trusting a prior handshake which
        // could have described a service that has since been replaced.
        if repository_key.is_some_and(|key| key != self.repository_key) {
            return Err(error(
                ErrorCode::RepositoryMismatch,
                "service repository identity differs",
            ));
        }
        self.handle(method)
    }

    pub(crate) fn handle(&self, method: &Method) -> Result<Reply, Error> {
        let mut store = self.store().map_err(|e| error(ErrorCode::Unavailable, e))?;
        match method {
            Method::Repository {} => Ok(Reply::Repository {
                identity: wire::RepositoryIdentity {
                    key: self.repository_key.clone(),
                    repository_uuid: self.repository.uuid.clone(),
                    root: self.repository.root.clone(),
                    common_dir: self.repository.common_dir.clone(),
                },
            }),
            Method::Submit {
                idempotency_key,
                operation,
                deadline_ms,
            } => {
                let now = now_ms().map_err(|e| error(ErrorCode::Unavailable, e))?;
                let previous = store
                    .find_request(&self.repository_key, idempotency_key)
                    .map_err(job_error)?;
                if previous.is_none() {
                    if *deadline_ms <= now || *deadline_ms > now.saturating_add(MAX_JOB_MS) {
                        return Err(error(
                            ErrorCode::InvalidRequest,
                            "job deadline must be within the next 30 minutes",
                        ));
                    }
                    if store
                        .outstanding_count(&self.repository_key)
                        .map_err(job_error)?
                        >= MAX_OUTSTANDING
                    {
                        return Err(error(
                            ErrorCode::Unavailable,
                            "outstanding job limit reached",
                        ));
                    }
                }
                let submission = store
                    .submit(
                        &JobRequest {
                            repository: self.repository_key.clone(),
                            idempotency_key: idempotency_key.clone(),
                            operation: operation.clone(),
                            deadline_ms: *deadline_ms,
                        },
                        now,
                    )
                    .map_err(job_error)?;
                Ok(Reply::Submitted {
                    job: Status::from(&submission.job),
                    joined: submission.joined,
                })
            }
            Method::Lookup { idempotency_key } => Ok(Reply::Lookup {
                job: store
                    .find_request(&self.repository_key, idempotency_key)
                    .map_err(job_error)?
                    .as_ref()
                    .map(Status::from),
            }),
            Method::Status { job_id }
            | Method::Cancel { job_id }
            | Method::ResultChunk { job_id, .. } => {
                let job = store.get(*job_id).map_err(job_error)?;
                if job.repository != self.repository_key {
                    return Err(error(
                        ErrorCode::NotFound,
                        "job is outside this service repository",
                    ));
                }
                match method {
                    Method::Status { .. } => Ok(Reply::Status {
                        job: Status::from(&job),
                    }),
                    Method::Cancel { .. } => Ok(Reply::CancelRequested {
                        job: Status::from(
                            &store
                                .request_cancel(
                                    *job_id,
                                    now_ms().map_err(|e| error(ErrorCode::Unavailable, e))?,
                                )
                                .map_err(job_error)?,
                        ),
                    }),
                    Method::ResultChunk { offset, .. } => match job.completion {
                        Some(JobCompletion::Succeeded { result }) => wire::result_chunk(
                            *job_id,
                            &serde_json::to_string(&result)
                                .map_err(|e| error(ErrorCode::Internal, e))?,
                            *offset,
                        ),
                        _ => Err(error(ErrorCode::NotReady, "job has no successful result")),
                    },
                    _ => unreachable!(),
                }
            }
        }
    }
}
