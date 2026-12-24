//! CPU time of this process and its children.

/// CPU time this process and its reaped children used, in milliseconds:
/// `{"user", "system", "children_user", "children_system"}`. A command that
/// runs for minutes on a shared machine (the detached worker) shows here
/// whether it computed or waited.
#[cfg(unix)]
pub(in super::super) fn process_cpu_ms() -> Option<serde_json::Value> {
    fn usage(who: libc::c_int) -> Option<(u64, u64)> {
        // SAFETY: `rusage` is plain data that `getrusage` fully initialises
        // on success; it is read only then.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: a valid pointer to a local `rusage` and a valid `who`.
        if unsafe { libc::getrusage(who, &mut usage) } != 0 {
            return None;
        }
        let millis = |time: libc::timeval| {
            u64::try_from(time.tv_sec).unwrap_or(0) * 1_000
                + u64::try_from(time.tv_usec).unwrap_or(0) / 1_000
        };
        Some((millis(usage.ru_utime), millis(usage.ru_stime)))
    }
    let (user, system) = usage(libc::RUSAGE_SELF)?;
    let (children_user, children_system) = usage(libc::RUSAGE_CHILDREN).unwrap_or((0, 0));
    Some(serde_json::json!({
        "user": user,
        "system": system,
        "children_user": children_user,
        "children_system": children_system,
    }))
}

#[cfg(not(unix))]
pub(in super::super) fn process_cpu_ms() -> Option<serde_json::Value> {
    None
}
