use super::*;

/// The peer verdict from what the kernel said. Fail closed at every step: a
/// peer that cannot be identified, a sandbox probe that is missing or
/// errors, are all refusals. The sandbox is asked about the audit token (pid
/// version included), never a bare pid, and the token's effective uid must
/// agree with `getpeereid`.
pub fn judge(
    hub_uid: u32,
    peer_uid: io::Result<u32>,
    peer_token: io::Result<AuditToken>,
    sandboxed: impl FnOnce(&AuditToken) -> Result<bool, &'static str>,
) -> Result<(), &'static str> {
    let uid = peer_uid.map_err(|_| "peer_unidentified")?;
    if uid != hub_uid {
        return Err("peer_uid_mismatch");
    }
    let token = peer_token.map_err(|_| "peer_unidentified")?;
    // `val[1]` is the effective uid, `val[5]` the pid.
    if token[1] != uid || token[5] == 0 {
        return Err("peer_unidentified");
    }
    match sandboxed(&token)? {
        false => Ok(()),
        true => Err("peer_sandboxed"),
    }
}

/// Whether a hub judges its peers. The launchd hub always does (where the
/// kernel cannot answer, the check fails closed and nothing attaches). A hub
/// an unsandboxed `connect` started does where the sandbox can be queried,
/// which is macOS only: elsewhere `current_process_sandboxed` is always
/// false, and installing the check would refuse every attach of a hub that
/// never had one.
pub fn hub_checks_peers(launchd: bool, sandboxed: bool) -> bool {
    launchd || (cfg!(target_os = "macos") && !sandboxed)
}

/// The audit token (`LOCAL_PEERTOKEN`) of the process that connected `stream`.
#[cfg(target_os = "macos")]
pub(crate) fn peer_token(stream: &UnixStream) -> io::Result<AuditToken> {
    use std::os::fd::AsRawFd;
    /// `SOL_LOCAL` and `LOCAL_PEERTOKEN` of `<sys/un.h>`.
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERTOKEN: libc::c_int = 0x006;
    let mut token: AuditToken = [0; 8];
    let mut length = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: the descriptor is an open socket owned by `stream` for this
    // call; `token` and `length` are valid, writable and sized for an
    // `audit_token_t` (eight 32-bit values).
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            SOL_LOCAL,
            LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize != std::mem::size_of_val(&token) {
        return Err(io::Error::other("a short audit token"));
    }
    Ok(token)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn peer_token(_stream: &UnixStream) -> io::Result<AuditToken> {
    Err(io::Error::other("peer tokens are read on macOS only"))
}
