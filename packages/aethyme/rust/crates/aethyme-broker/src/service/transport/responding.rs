//! Answering one client.

use super::*;

pub(super) fn respond(mut stream: UnixStream, jobs: Option<&JobRuntime>) -> io::Result<()> {
    let bytes = read_bytes(&mut stream)?;
    #[derive(serde::Deserialize)]
    struct Header {
        protocol_version: u32,
        request_id: u64,
    }
    let header: Header = serde_json::from_slice(&bytes)?;
    if header.protocol_version == job_protocol::VERSION {
        let result = match serde_json::from_slice::<job_protocol::Request>(&bytes) {
            Ok(request) => match jobs {
                Some(jobs) => {
                    jobs.handle_scoped(&request.method, request.repository_key.as_deref())
                }
                None => Err(job_protocol::Error {
                    code: job_protocol::ErrorCode::JobsDisabled,
                    message: "job service is not enabled".into(),
                }),
            },
            Err(_) => Err(job_protocol::Error {
                code: job_protocol::ErrorCode::InvalidRequest,
                message: "invalid job request".into(),
            }),
        };
        return write_message(
            &mut stream,
            &job_protocol::Response {
                protocol_version: job_protocol::VERSION,
                request_id: header.request_id,
                result,
            },
        );
    }
    let request: Request = if header.protocol_version == protocol::PROTOCOL_VERSION {
        serde_json::from_slice(&bytes)?
    } else {
        Request {
            protocol_version: header.protocol_version,
            ..Request::ping(header.request_id)
        }
    };
    let result = request.validate().map(|()| Pong {
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").into(),
        build_identity: aethyme_engine::daemon::runtime_build_identity(),
    });
    write_message(
        &mut stream,
        &Response {
            protocol_version: protocol::PROTOCOL_VERSION,
            request_id: request.request_id,
            result,
        },
    )
}
