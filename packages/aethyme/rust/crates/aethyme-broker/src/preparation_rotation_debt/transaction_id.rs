//! Naming a new transaction.

use super::*;

static NEXT_TRANSACTION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn new_transaction_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    format!(
        "{nanos:016x}{:08x}{:08x}",
        std::process::id(),
        NEXT_TRANSACTION.fetch_add(1, Ordering::Relaxed) as u32
    )
}
