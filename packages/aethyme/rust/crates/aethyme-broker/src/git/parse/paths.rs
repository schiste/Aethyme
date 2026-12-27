//! Lists of paths.

use super::*;

/// Extract paths from newline-separated path listings (`git diff
/// --name-only`, `git diff-tree --name-only`, `git ls-files`), keeping
/// only lines that can actually be git-emitted paths — the same shim
/// hazard class as [`parse_porcelain_paths`] (#43). Observed in the
/// wild: a `--- Changes ---` section header decorating dirty diff
/// listings, which a naive per-line parse turns into a phantom implicit
/// lease that EVERY dirty session appears to hold — warning all session
/// pairs against each other.
///
/// Grammar: these listings never contain blank lines or diff-rendering
/// artifacts (`--- `/`+++ ` file headers, `diff --git`, `@@` hunks),
/// and git C-quotes any path containing bytes outside printable ASCII
/// (`core.quotePath` applies to path listings), so an unquoted line
/// with such bytes (the `ok ✓` decoration class) is not a path either.
/// Trade-off, same stance as #43: a repo file literally named like a
/// decoration line is dropped; with quoting disabled by hand, raw
/// non-ASCII paths are too. Both are vanishingly rare next to the
/// observed shim corruption.
pub(in super::super) fn parse_path_lines(out: &str) -> Vec<String> {
    out.lines()
        .filter(|line| {
            if line.is_empty()
                || *line == "---"
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("diff --git ")
                || line.starts_with("@@ ")
            {
                return false;
            }
            line.starts_with('"') || line.bytes().all(|b| (0x20..0x7f).contains(&b))
        })
        .map(str::to_string)
        .collect()
}

/// Extract paths from NUL-separated (`-z`) git output — the stronger
/// sibling of [`parse_path_lines`] for the implicit-lease surface. Real
/// paths never contain NUL or newline, so a chunk with an embedded
/// newline betrays a shim decoration glued onto a path and is dropped;
/// unlike the line grammar, an all-printable-ASCII decoration (e.g.
/// `3 files changed`) cannot slip through as a phantom path, and
/// non-ASCII paths arrive raw instead of C-quoted. Conservative by
/// design: a decoration can swallow the one path it was glued to, but
/// no decoration ever becomes a lease.
pub(in super::super) fn parse_nul_paths(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|chunk| !chunk.is_empty() && !chunk.contains('\n'))
        .map(str::to_string)
        .collect()
}

/// Decode raw `-z` path output for cleanup-authority checks. Unlike the
/// implicit-lease parser above, a newline is valid filename content here and
/// must be preserved. Malformed framing and non-UTF-8 names refuse the check.
pub(in super::super) fn parse_nul_paths_strict(
    out: &[u8],
    args: &[&str],
) -> Result<Vec<String>, GitError> {
    let invalid = || GitError::UntrustedOutput {
        detail: format!(
            "git {} emitted malformed or non-UTF-8 NUL-separated paths",
            args.join(" ")
        ),
    };
    if out.is_empty() {
        return Ok(Vec::new());
    }
    if out.last() != Some(&0) {
        return Err(invalid());
    }

    out[..out.len() - 1]
        .split(|byte| *byte == 0)
        .map(|path| {
            if path.is_empty() {
                return Err(invalid());
            }
            std::str::from_utf8(path)
                .map(str::to_string)
                .map_err(|_| invalid())
        })
        .collect()
}
