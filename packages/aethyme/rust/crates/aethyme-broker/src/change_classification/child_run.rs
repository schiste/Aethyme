//! Running a child process with bounded input.

use super::*;

/// Own the child while stdin and stdout make progress concurrently. Writing
/// first can deadlock when the child fills stdout before it has read all of
/// stdin. Keep the Child available until `wait` succeeds so every error path
/// can kill and reap it before joining workers.
pub(super) fn run_child_with_input(
    mut command: std::process::Command,
    input: Vec<u8>,
    max_output_bytes: usize,
) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let output_limit = max_output_bytes
        .checked_add(1)
        .ok_or_else(|| std::io::Error::other("check-attr output limit overflow"))?;
    let mut child = ChildReaper::new(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let Some(mut stdin) = child.child.stdin.take() else {
        let error = std::io::Error::other("child stdin was not piped");
        return Err(terminate_after_error(&mut child, error));
    };
    let Some(stdout) = child.child.stdout.take() else {
        drop(stdin);
        let error = std::io::Error::other("child stdout was not piped");
        return Err(terminate_after_error(&mut child, error));
    };
    let writer = match std::thread::Builder::new()
        .name("git check-attr stdin".into())
        .spawn(move || stdin.write_all(&input))
    {
        Ok(writer) => writer,
        Err(error) => {
            drop(stdout);
            return Err(terminate_after_error(&mut child, error));
        }
    };
    let reader = match std::thread::Builder::new()
        .name("git check-attr stdout".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take(output_limit as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let cleanup = child.terminate();
            let child_reaped = cleanup.is_ok();
            let error = add_error_context(error, "reap check-attr child", cleanup);
            if child_reaped {
                return Err(add_error_context(
                    error,
                    "finish check-attr input writer",
                    join_writer(writer),
                ));
            }
            crate::warn_unrecorded(
                "join check-attr input writer after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "writer left detached while ChildReaper retries cleanup",
                )),
            );
            drop(writer);
            return Err(error);
        }
    };

    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let cleanup = child.terminate();
            let child_reaped = cleanup.is_ok();
            let error = add_error_context(error, "reap check-attr child", cleanup);
            if child_reaped {
                let error =
                    add_error_context(error, "finish check-attr input writer", join_writer(writer));
                return Err(add_error_context(
                    error,
                    "finish check-attr output reader",
                    join_reader(reader).map(|_| ()),
                ));
            }
            crate::warn_unrecorded(
                "join check-attr input writer after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "writer left detached while ChildReaper retries cleanup",
                )),
            );
            crate::warn_unrecorded(
                "join check-attr output reader after child cleanup failed",
                Err::<(), _>(std::io::Error::other(
                    "reader left detached while ChildReaper retries cleanup",
                )),
            );
            drop(writer);
            drop(reader);
            return Err(error);
        }
    };
    let written = join_writer(writer);
    let stdout = join_reader(reader);
    let stdout = match (written, stdout) {
        (Ok(()), Ok(stdout)) => stdout,
        (Err(write_error), Ok(_)) => return Err(write_error),
        (Ok(()), Err(read_error)) => return Err(read_error),
        (Err(write_error), Err(read_error)) => {
            return Err(std::io::Error::other(format!(
                "check-attr stdin failed: {write_error}; stdout failed: {read_error}"
            )));
        }
    };
    if stdout.len() > max_output_bytes {
        return Err(std::io::Error::other(
            "git check-attr output exceeded the expected bound",
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}
