//! The helper watching its child and control socket.

use super::*;

#[cfg(unix)]
pub(super) fn observe_direct_child(
    target: Option<&crate::store::guarded_exec::HelperObservationTarget>,
    child: &mut std::process::Child,
    cancelled: bool,
) {
    let Some(target) = target else {
        return;
    };
    match child.try_wait() {
        Ok(Some(status)) => {
            let outcome = if cancelled {
                "cancelled"
            } else if status.success() {
                "succeeded"
            } else {
                "failed"
            };
            crate::warn_unrecorded(
                "persist direct-child helper observation",
                target.record(outcome, status.code()),
            );
        }
        Ok(None) => {}
        Err(error) => crate::warn_unrecorded(
            "inspect direct child for helper observation",
            Err::<(), _>(error),
        ),
    }
}

#[cfg(unix)]
pub(super) fn validate_control_socket(fd: RawFd) -> io::Result<()> {
    let mut socket_type: libc::c_int = 0;
    let mut type_length = std::mem::size_of_val(&socket_type) as libc::socklen_t;
    // SAFETY: these pointers reference initialized, writable stack values and
    // type_length gives the exact socket_type buffer size for getsockopt.
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut socket_type as *mut libc::c_int).cast(),
            &mut type_length,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if socket_type != libc::SOCK_STREAM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "inline helper control descriptor is not a stream socket",
        ));
    }
    // SAFETY: sockaddr_storage contains only integer fields and padding, for
    // which the all-zero bit pattern is valid. Initialize it before the call.
    let mut peer: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut peer_length = std::mem::size_of_val(&peer) as libc::socklen_t;
    // SAFETY: peer and peer_length are writable stack values; peer_length
    // supplies the complete buffer capacity. getpeername also checks connection.
    if unsafe {
        libc::getpeername(
            fd,
            (&mut peer as *mut libc::sockaddr_storage).cast(),
            &mut peer_length,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if peer.ss_family as libc::c_int != libc::AF_UNIX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "inline helper control descriptor is not a connected Unix socket",
        ));
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn terminate_owned_group_from_live_helper() -> io::Result<()> {
    // SAFETY: the helper created this process group with its own pid as leader
    // and has not reaped itself. It therefore still pins the numeric group id.
    let (pid, group) = unsafe { (libc::getpid(), libc::getpgrp()) };
    if pid <= 1 || group != pid {
        return Err(io::Error::other(
            "cannot prove the inline helper still pins its process group",
        ));
    }
    // SAFETY: the helper is a live member and leader of this exact owned group;
    // SIGKILL stops remaining in-group writers without a recycled-id window.
    if unsafe { libc::killpg(group, libc::SIGKILL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn stop_owned_command(child: &mut std::process::Child) -> bool {
    use std::time::{Duration, Instant};
    match child.try_wait() {
        Ok(Some(_)) => return true,
        Ok(None) => {}
        Err(error) => {
            crate::warn_unrecorded(
                "inspect supervised command before stop",
                Err::<(), _>(error),
            );
            return false;
        }
    }
    if let Err(error) = child.kill() {
        crate::warn_unrecorded("stop supervised command", Err::<(), _>(error));
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                crate::warn_unrecorded(
                    "supervised command reap remains incomplete",
                    Err::<(), _>(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "owned command did not reap before cleanup deadline",
                    )),
                );
                return false;
            }
            Err(error) => {
                crate::warn_unrecorded("poll supervised command reap", Err::<(), _>(error));
                return false;
            }
        }
    }
}
