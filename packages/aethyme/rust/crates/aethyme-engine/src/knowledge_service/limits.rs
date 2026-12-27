//! One constant per size limit, and the refusal that names the one that was hit.
use std::cell::RefCell;
use std::fmt::Display;

/// A request over the service, MCP or `curate` standard input: untrusted.
pub(crate) const REQUEST_BYTES: usize = 64 * 1024;
pub(crate) const REQUEST_DOCUMENTS: usize = 64;
/// The selection `publish` reads from the user's own checkout.
pub(crate) const PUBLISH_BYTES: usize = 512 * 1024;
pub(crate) const PUBLISH_DOCUMENTS: usize = 512;
/// `delivery.json`: a path or two for each published record.
pub(crate) const DELIVERY_BYTES: usize = 512 * 1024;
pub(crate) const PATHS_PER_RECORD: usize = 32;
pub(crate) const SUBDOMAINS: usize = 16;
pub(crate) const SLUG_BYTES: usize = 80;
pub(crate) const TITLE_BYTES: usize = 180;
pub(crate) const LANGUAGE_BYTES: usize = 35;
pub(crate) const LINKS: usize = 12;
pub(crate) const PASSAGE_LINES: usize = 80;
pub(crate) const PASSAGE_BYTES: usize = 4096;
pub(crate) const PATH_BYTES: usize = 400;
pub(crate) const SOURCE_BYTES: usize = 256 * 1024;

thread_local! {
    static DETAIL: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Keep why the next `invalid` reply was refused.
pub(crate) fn note(detail: String) {
    DETAIL.set(Some(detail));
}

/// The detail of the last refusal, once. A caller that ignores a refusal takes
/// it too, so it never explains a later one.
pub(crate) fn take() -> Option<String> {
    DETAIL.take()
}

/// `actual` may not exceed `allowed`.
pub(crate) fn check(
    what: impl Display,
    actual: usize,
    allowed: usize,
    action: &str,
) -> Result<(), &'static str> {
    if actual <= allowed {
        return Ok(());
    }
    note(format!(
        "{what}: {actual}, over the limit of {allowed}. {action}"
    ));
    Err("invalid")
}

#[cfg(test)]
#[test]
fn a_limit_passes_at_its_value_and_names_itself_one_over() {
    assert_eq!(check("documents", 512, PUBLISH_DOCUMENTS, "Stop."), Ok(()));
    assert_eq!(take(), None);
    assert_eq!(
        check("documents", 513, PUBLISH_DOCUMENTS, "Stop."),
        Err("invalid")
    );
    assert_eq!(
        take().unwrap(),
        "documents: 513, over the limit of 512. Stop."
    );
    assert_eq!(take(), None);
}
