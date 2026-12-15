//! Header-line helpers for the unified-patch parser: path extraction. Pure
//! string functions with no I/O.

/// Trim a `---`/`+++`/`rename` path: drop a trailing tab-separated timestamp
/// or annotation and surrounding quotes. `/dev/null` and empty are `None`.
/// Git C-quoted escapes (`\303\251`) are not decoded: such a path will not
/// match any unit and degrades to `partial`, never to a silent miss.
fn clean_header(raw: &str) -> Option<&str> {
    let raw = raw.split('\t').next().unwrap_or(raw).trim();
    let raw = raw
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(raw);
    (raw != "/dev/null" && !raw.is_empty()).then_some(raw)
}

/// Header path, with the `a/`/`b/` prefix dropped only when `strip` is set.
pub(super) fn header_path(raw: &str, strip: bool) -> Option<String> {
    let raw = clean_header(raw)?;
    let path = if strip {
        raw.strip_prefix("a/")
            .or_else(|| raw.strip_prefix("b/"))
            .unwrap_or(raw)
    } else {
        raw
    };
    Some(path.to_string())
}

/// True when the `---` and `+++` paths carry git's `a/` and `b/` prefixes
/// consistently (a `/dev/null` side is neutral; at least one side must be a
/// real path). A `--no-prefix` diff, or a lone prefix, is not consistent.
pub(super) fn prefixes_consistent(old_raw: &str, new_raw: &str) -> bool {
    let old = clean_header(old_raw);
    let new = clean_header(new_raw);
    let old_ok = old.is_none_or(|path| path.starts_with("a/"));
    let new_ok = new.is_none_or(|path| path.starts_with("b/"));
    (old.is_some() || new.is_some()) && old_ok && new_ok
}

/// Best-effort `(old, new, prefixed)` from a `diff --git` line. `prefixed` is
/// `Some` only when the line itself shows whether git used `a/`/`b/`. The
/// `---`/`+++`/`rename` lines that follow are authoritative; this only
/// supplies a fallback for mode-only or binary changes.
pub(super) fn git_header_paths(rest: &str) -> (Option<String>, Option<String>, Option<bool>) {
    let midpoint = rest.len() / 2;
    if rest.len() % 2 == 1 && rest.as_bytes()[midpoint] == b' ' {
        let (left, right) = (&rest[..midpoint], &rest[midpoint + 1..]);
        if prefixes_consistent(left, right)
            && let (Some(old), Some(new)) = (header_path(left, true), header_path(right, true))
            && old == new
        {
            return (Some(old), Some(new), Some(true));
        }
        if left == right {
            return (
                header_path(left, false),
                header_path(right, false),
                Some(false),
            );
        }
    }
    match rest.rfind(" b/") {
        Some(split) if prefixes_consistent(&rest[..split], &rest[split + 1..]) => (
            header_path(&rest[..split], true),
            header_path(&rest[split + 1..], true),
            Some(true),
        ),
        _ => (None, None, None),
    }
}
