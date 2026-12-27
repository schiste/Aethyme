use super::*;

/// The pass-throughs already made by this exec chain. The counter is
/// `<pid>:<n>`: an exec keeps the pid, so a value naming this process comes
/// from a shim that exec'd into this one (a loop candidate), and any other
/// value was inherited from a parent process and starts a fresh chain. A
/// nested call (`npm run` -> `npx`) is a new process and is never counted.
pub fn chain_hops(value: Option<&OsStr>, pid: u32) -> u32 {
    value
        .and_then(OsStr::to_str)
        .and_then(|text| text.split_once(':'))
        .filter(|(owner, _)| owner.parse::<u32>().ok() == Some(pid))
        .and_then(|(_, hops)| hops.parse().ok())
        .unwrap_or(0)
}

/// The counter value a pass-through hands to the real tool.
pub fn next_hops(pid: u32, hops: u32) -> String {
    format!("{pid}:{}", hops + 1)
}

/// Whether a shim must pass through without matching.
pub fn guard_active(guard: Option<&OsStr>, depth_value: Option<&OsStr>) -> bool {
    guard.is_some() || count(depth_value) >= MAX_DEPTH
}
