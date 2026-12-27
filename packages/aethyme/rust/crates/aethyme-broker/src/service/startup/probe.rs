//! Probing whether a service is already listening.

use super::*;

pub(super) fn same_inode(first: &Metadata, second: &Metadata) -> bool {
    (first.dev(), first.ino()) == (second.dev(), second.ino())
}

pub(super) fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "service startup paths changed",
    )
}

/// Only a missing or refused socket establishes absence. An incompatible,
/// unhealthy or unresponsive live endpoint is preserved and reported.
pub(super) fn probe(location: &ServiceDirectory) -> io::Result<Option<Pong>> {
    let health = match transport::ping(&location.directory) {
        Ok(response) => response
            .result
            .map_err(|error| io::Error::other(error.message))?,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if health.pid == 0
        || health.version != env!("CARGO_PKG_VERSION")
        || health.build_identity != aethyme_engine::daemon::runtime_build_identity()
    {
        return Err(io::Error::other(
            "service build identity differs; stop or upgrade it explicitly",
        ));
    }
    let reply = transport::scoped_job_request(
        &location.directory,
        &location.repository.key,
        Method::Repository {},
    )?
    .result
    .map_err(|error| io::Error::other(error.message))?;
    if reply
        != (Reply::Repository {
            identity: location.repository.clone(),
        })
    {
        return Err(io::Error::other("service repository owner differs"));
    }
    Ok(Some(health))
}
