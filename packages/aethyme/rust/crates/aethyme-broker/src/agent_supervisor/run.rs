//! The supervisor's own run.

use super::*;

#[cfg(unix)]
pub(super) fn run(payload: &str) -> io::Result<u8> {
    use crate::gates::bounded_log::{
        AGENT_LOG_MAX_BYTES, BoundedGateLog, PIPE_DRAIN_GRACE, drain_pipe, set_nonblocking,
    };
    use std::fs::File;
    use std::io::{Read as _, Write as _};
    use std::os::fd::FromRawFd as _;
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    // SAFETY: duplicate the inherited precreated log descriptor, then own only
    // that duplicate. No raw agent output or diagnostics go to stderr.
    let descriptor = unsafe { libc::fcntl(libc::STDERR_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl returned a fresh valid descriptor; this File assumes its
    // sole ownership and closes only that duplicate.
    let log = unsafe { File::from_raw_fd(descriptor) };
    // Diagnostics and panics must never append to the bounded log outside its
    // collector. The retained duplicate is CLOEXEC and is not passed to agents.
    use std::os::fd::AsRawFd as _;
    let null = File::open("/dev/null")?;
    // SAFETY: null owns a live descriptor and STDERR_FILENO is a valid dup2
    // target; no Rust handle owns the inherited stderr descriptor.
    if unsafe { libc::dup2(null.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // The launcher creates this group before exec. Without that binding a
    // private invocation must never signal an interactive or unrelated group.
    // SAFETY: these kernel identity queries take no arguments or pointers.
    let (group, pid) = unsafe { (libc::getpgrp(), libc::getpid()) };
    if group != pid {
        return Err(io::Error::other(
            "agent supervisor is not its owned group leader",
        ));
    }
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(io::Error::other("oversized agent launch payload"));
    }
    let launch: Launch = serde_json::from_str(payload).map_err(io::Error::other)?;
    if launch.command.len() > 16 * 1024
        || launch.nonce.is_empty()
        || launch.nonce.len() > 96
        || !launch
            .nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-')
    {
        return Err(io::Error::other("invalid agent launch fields"));
    }
    for path in [
        &launch.executable,
        &launch.repository,
        &launch.common_dir,
        &launch.worktree,
    ] {
        if !path.is_absolute() || path.canonicalize()? != *path {
            return Err(io::Error::other("noncanonical agent launch path"));
        }
    }
    if std::env::current_exe()?.canonicalize()? != launch.executable
        || std::env::current_dir()?.canonicalize()? != launch.worktree
    {
        return Err(io::Error::other("agent launch runtime or cwd mismatch"));
    }
    let checkout = crate::git::GitRepo::discover(&launch.worktree).map_err(io::Error::other)?;
    if checkout
        .main_root()
        .map_err(io::Error::other)?
        .canonicalize()?
        != launch.repository
        || checkout
            .git_common_dir()
            .map_err(io::Error::other)?
            .canonicalize()?
            != launch.common_dir
    {
        return Err(io::Error::other("agent launch repository binding mismatch"));
    }
    let repository = crate::git::GitRepo::discover(&launch.repository).map_err(io::Error::other)?;
    // Validate the inherited private capsule before any broker open or command.
    crate::broker::BrokerStorageContext::capture_for_repository(&repository)
        .map_err(io::Error::other)?;
    let metadata = log.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.dev() != launch.log_device
        || metadata.ino() != launch.log_inode
    {
        return Err(io::Error::other("agent log descriptor identity mismatch"));
    }
    let mut collector = BoundedGateLog::from_file(log, AGENT_LOG_MAX_BYTES, "agent")?;
    collector.write_header(b"aethyme: agent capture initially INCOMPLETE; only a final COMPLETE footer confirms capture\n")?;
    collector.sync_data()?;
    if std::env::var_os("AETHYME_AGENT_SUPERVISOR_PROGRESS").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let mut progress = io::stdout().lock();
        writeln!(progress, "AETHYME_AGENT_VALIDATED {}", launch.nonce)?;
        progress.flush()?;
    }
    let mut cleanup = start_cleanup_watcher()?;
    let mut ready = io::stdout().lock();
    writeln!(ready, "AETHYME_AGENT_READY {}", launch.nonce)?;
    ready.flush()?;
    drop(ready);
    let mut token = Vec::new();
    io::stdin().lock().take(128).read_to_end(&mut token)?;
    if token != format!("{GO}\n").as_bytes() {
        return Ok(125);
    }

    // Under the process-wide spawn lock: the agent lives for the session,
    // and must not inherit a pipe another thread is spawning a child with.
    let mut child = crate::bounded_output::spawn_serialized(
        Command::new("sh")
            .arg("-c")
            .arg(&launch.command)
            .current_dir(&launch.worktree)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    // Keep the shell in the supervisor's process group so the broker owns one
    // exact group. This does not contain descendants that deliberately setsid.
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("missing stderr"))?;
    if let Err(error) = set_nonblocking(&stdout).and_then(|()| set_nonblocking(&stderr)) {
        stop_direct_child(&mut child);
        return Err(error);
    }
    let collector = Arc::new(Mutex::new(collector));
    let stop = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let first = Arc::new(AtomicI64::new(-1));
    let error = Arc::new(Mutex::new(None));
    let started = Instant::now();
    #[cfg(test)]
    let inject_stdout_failure = std::env::var_os("AETHYME_TEST_AGENT_DRAIN_FAILURE").is_some();
    macro_rules! drainer {
        ($pipe:expr, $inject:expr) => {{
            let (c, s, f, t, e) = (
                collector.clone(),
                stop.clone(),
                failed.clone(),
                first.clone(),
                error.clone(),
            );
            std::thread::Builder::new()
                .name("aethyme-agent-log".into())
                .spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        #[cfg(test)]
                        if inject_stdout_failure && $inject {
                            return Err(io::Error::other("injected agent pipe read failure"));
                        }
                        drain_pipe($pipe, c, s, t, f.clone(), e.clone(), started)
                    }))
                    .unwrap_or_else(|_| Err(io::Error::other("agent drainer panicked")));
                    if let Err(error) = &result {
                        f.store(true, Ordering::Release);
                        let mut slot = e.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        if slot.is_none() {
                            *slot = Some(error.to_string().chars().take(512).collect());
                        }
                    }
                    result
                })
        }};
    }
    let out = match drainer!(stdout, true) {
        Ok(handle) => handle,
        Err(error) => {
            stop_direct_child(&mut child);
            return Err(error);
        }
    };
    let err = match drainer!(stderr, false) {
        Ok(handle) => handle,
        Err(error) => {
            stop.store(true, Ordering::Release);
            stop_direct_child(&mut child);
            crate::warn_unrecorded(
                "join first agent collector",
                out.join()
                    .map_err(|_| io::Error::other("collector panic"))
                    .and_then(|result| result),
            );
            return Err(error);
        }
    };
    // This subprocess is the sole waiter for the shell. It survives launcher
    // exit and never signals a reaped PID or a process-group id after reaping.
    let status = loop {
        if !matches!(cleanup.try_wait(), Ok(None)) {
            let mut log = collector
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            log.write_note(
                b"\naethyme: cleanup watcher exited before agent completion; capture INCOMPLETE\n",
            );
            crate::warn_unrecorded("persist cleanup watcher failure", log.sync_data());
            // This process remains the original group leader. A failed watcher
            // must not turn into permission to leave its command running.
            // SAFETY: this live, verified group leader pins its own group id;
            // SIGKILL targets only that owned group, including this process.
            unsafe {
                libc::killpg(libc::getpid(), libc::SIGKILL);
            }
            std::process::exit(125);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(error) => break Err(error),
            Ok(None) if failed.load(Ordering::Acquire) => {
                break Err(io::Error::other(
                    "agent pipe capture failed while command was running",
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    };
    let deadline = Instant::now() + PIPE_DRAIN_GRACE;
    while !(out.is_finished() && err.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let held_pipes = !(out.is_finished() && err.is_finished());
    stop.store(true, Ordering::Release);
    let out_ok = matches!(out.join(), Ok(Ok(())));
    let err_ok = matches!(err.join(), Ok(Ok(())));
    let mut collector = collector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(detail) = error
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_deref()
    {
        let detail = detail.chars().take(512).collect::<String>();
        collector.write_note(format!("\naethyme: agent pipe capture error: {detail}\n").as_bytes());
    }
    let cleanup_ready = matches!(cleanup.try_wait(), Ok(None));
    let summary = collector.finish();
    let complete = cleanup_ready
        && status.is_ok()
        && !held_pipes
        && out_ok
        && err_ok
        && !failed.load(Ordering::Acquire)
        && !summary.incomplete;
    collector.append_note_after_finish(if complete {
        b"\naethyme: agent capture COMPLETE\n"
    } else {
        b"\naethyme: agent capture INCOMPLETE (pipe, process or storage failure)\n"
    });
    collector.sync_data()?;
    if !cleanup_ready {
        // SAFETY: this live, verified group leader still pins its own group id.
        // Killing that group includes this process and its owned descendants.
        unsafe {
            libc::killpg(libc::getpid(), libc::SIGKILL);
        }
        std::process::exit(125);
    }
    let status = status?;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
        .clamp(0, 255) as u8)
}
