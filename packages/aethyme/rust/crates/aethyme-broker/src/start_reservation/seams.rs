//! Seams that tests switch on.

use super::*;

/// Run (and clear) the test seam, if one is set on this thread.
pub(crate) fn run_before_add_hook(_destination: &Path, _branch: &str) {
    #[cfg(test)]
    {
        let hook = BEFORE_ADD_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(hook) = hook {
            hook(_destination, _branch);
        }
    }
}

/// Whether the test seam above is active on this thread; always false in
/// production builds.
pub(crate) fn recorded_path_reuse_allowed() -> bool {
    #[cfg(test)]
    {
        RECORDED_PATH_REUSE.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}
