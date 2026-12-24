//! Calling the Docker API.

use super::*;

pub(super) struct Client {
    pub(super) child: std::process::Child,
    pub(super) reaped: bool,
}

impl Drop for Client {
    fn drop(&mut self) {
        if !self.reaped {
            crate::warn_unrecorded("stop an unreaped Docker client", self.child.kill());
            crate::warn_unrecorded("reap a Docker client", self.child.wait());
        }
    }
}

pub(super) struct Response {
    pub(in super::super) status: std::process::ExitStatus,
    pub(in super::super) file: tempfile::NamedTempFile,
    pub(in super::super) error: String,
}

pub(super) fn call(
    cli: &Connection,
    args: &[String],
    limit: u64,
    timeout: Duration,
) -> Result<Response, SupervisorError> {
    let mut pinned = strings(&["--host", &cli.endpoint]);
    pinned.extend_from_slice(args);
    call_raw(&cli.cli, &pinned, limit, timeout)
}

pub(super) fn call_raw(
    cli: &Path,
    args: &[String],
    limit: u64,
    timeout: Duration,
) -> Result<Response, SupervisorError> {
    let output = tempfile::NamedTempFile::new()?;
    let stderr = tempfile::NamedTempFile::new()?;
    let child = Command::new(cli)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output.reopen()?))
        .stderr(Stdio::from(stderr.reopen()?))
        .spawn()?;
    let mut process = Client {
        child,
        reaped: false,
    };
    let started = Instant::now();
    let status = loop {
        if let Some(status) = process.child.try_wait()? {
            break status;
        }
        if started.elapsed() > timeout
            || output.as_file().metadata()?.len() > limit
            || stderr.as_file().metadata()?.len() > RESPONSE_LIMIT
        {
            crate::warn_unrecorded("stop the exact Docker client", process.child.kill());
            crate::warn_unrecorded("reap the exact Docker client", process.child.wait());
            return Err(SupervisorError::Infrastructure(
                "bounded Docker operation did not complete".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    process.reaped = true;
    if output.as_file().metadata()?.len() > limit
        || stderr.as_file().metadata()?.len() > RESPONSE_LIMIT
    {
        return Err(SupervisorError::Limit);
    }
    let error = String::from_utf8_lossy(&std::fs::read(stderr.path())?).into_owned();
    Ok(Response {
        status,
        file: output,
        error,
    })
}

pub(super) fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).into()).collect()
}
