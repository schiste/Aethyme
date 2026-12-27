use super::source::git;
use super::*;
// Cache lifetime is one bounded selection at one immutable Git commit.
pub(in crate::knowledge_service) fn load(
    root: &Path,
    revision: &str,
    path_arg: &str,
) -> Outcome<Vec<u8>> {
    // Two Git processes: callers read each file once per command.
    let _span = crate::phase_spans::span("knowledge_source_read");
    let record = git(root, &["ls-tree", "-zl", revision, "--", path_arg])?;
    let record = std::str::from_utf8(&record).map_err(|_| "invalid")?;
    let (header, path) = record.split_once('\t').ok_or("invalid")?;
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let [mode, "blob", oid, len] = fields.as_slice() else {
        return Err("invalid");
    };
    if !matches!(*mode, "100644" | "100755") || path.strip_suffix('\0') != Some(path_arg) {
        return Err("invalid");
    }
    let what = format!("bytes in the source file {path_arg}");
    let len = len.parse().map_err(|_| "invalid")?;
    limits::check(what, len, limits::SOURCE_BYTES, "Split the file.")?;
    git(root, &["cat-file", "blob", oid])
}
