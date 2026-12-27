//! Recognising broker-written names.

use super::*;

/// Whether `name` is a run directory name the broker writes:
/// `r<hex>-<hex>-<hex>`.
pub(crate) fn is_run_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('r') else {
        return false;
    };
    let parts = rest.split('-').collect::<Vec<_>>();
    name.len() <= RUN_NAME_MAX
        && parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Whether `name` is an alias link name the broker writes.
pub(super) fn is_alias_name(name: &str) -> bool {
    name.len() == ALIAS_NAME_LEN
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
