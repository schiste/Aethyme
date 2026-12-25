//! Retrying a `KERN_PROC_ALL` listing.

#[cfg(any(target_os = "macos", all(test, unix)))]
use super::*;

/// The two-call `KERN_PROC_ALL` pattern: `size_query` asks how many bytes
/// the table needs, `fetch(capacity)` lists into room for `capacity`
/// entries and returns the buffer and the bytes written. A table that grew
/// between the calls (`ENOMEM`) is fetched again with twice the room. A
/// fetch refused after the same sysctl answered the size query is not a
/// settled refusal (a sandbox refusing the name refuses the size query
/// too), so it is fetched once more, with twice the room, before it counts
/// as `Denied` (`holder_process_table_native_denied_retried`). A refused
/// size query is `Denied` at once; any other error, a short read or running
/// out of attempts is `Failed`.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) fn list_kinfo_with_retries<T>(
    element: usize,
    mut size_query: impl FnMut() -> Result<usize, i32>,
    mut fetch: impl FnMut(usize) -> Result<(Vec<T>, usize), i32>,
) -> Result<Vec<T>, NativeListingFailure> {
    let classify = |errno: i32| {
        kinfo_listing_outcome(Err(errno), element)
            .err()
            .unwrap_or(NativeListingFailure::Failed)
    };
    let needed = size_query().map_err(|errno| {
        let failure = classify(errno);
        if matches!(failure, NativeListingFailure::Denied) {
            // The size query itself was refused: nothing of the listing was
            // allowed, as under a sandbox that withholds `kern.proc`.
            crate::phase_telemetry::add(
                "holder_process_table_native_denied_size_query",
                Duration::ZERO,
            );
        }
        failure
    })?;
    let mut capacity = needed / element.max(1) + 64;
    let mut refusal_retried = false;
    for _ in 0..KINFO_FETCH_ATTEMPTS {
        match fetch(capacity) {
            Ok((mut buffer, size)) => {
                let count = kinfo_listing_outcome(Ok(size), element)?;
                buffer.truncate(count);
                return Ok(buffer);
            }
            Err(libc::ENOMEM) => capacity = capacity.saturating_mul(2),
            Err(libc::EPERM | libc::EACCES) if !refusal_retried => {
                refusal_retried = true;
                crate::phase_telemetry::add(
                    "holder_process_table_native_denied_retried",
                    Duration::ZERO,
                );
                capacity = capacity.saturating_mul(2);
            }
            Err(errno) => {
                let failure = classify(errno);
                if matches!(failure, NativeListingFailure::Denied) {
                    crate::phase_telemetry::add(
                        "holder_process_table_native_denied_fetch",
                        Duration::ZERO,
                    );
                }
                return Err(failure);
            }
        }
    }
    Err(NativeListingFailure::Failed)
}
