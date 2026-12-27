use super::*;

// ── the peer ───────────────────────────────────────────────────────────────

/// Decide whether the process at the other end of a hub connection may
/// attach by name. A seam: production asks the kernel, tests answer.
pub trait PeerInspector: Send + Sync + std::fmt::Debug {
    /// `Ok` for the hub's own user outside any sandbox, else a stable code.
    fn inspect(&self, stream: &UnixStream, hub_uid: u32) -> Result<(), &'static str>;
}

/// The kernel's answers: `getpeereid`, `LOCAL_PEERTOKEN` and
/// `sandbox_check_by_audit_token`.
#[derive(Debug, Clone, Copy)]
pub struct SystemPeers;

impl PeerInspector for SystemPeers {
    fn inspect(&self, stream: &UnixStream, hub_uid: u32) -> Result<(), &'static str> {
        let _span = crate::phase_telemetry::span("mcp_hub_peer_check");
        judge(
            hub_uid,
            super::super::hub::peer_uid(stream),
            peer_token(stream),
            crate::sandbox_context::token_sandboxed,
        )
    }
}
