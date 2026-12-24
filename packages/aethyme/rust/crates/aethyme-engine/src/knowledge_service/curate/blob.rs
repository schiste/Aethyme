use super::source::git;
use super::*;
// Cache lifetime is one bounded selection at one immutable Git commit.
pub(in crate::knowledge_service) fn load(
    root: &Path,
    revision: &str,
    path_arg: &str,
) -> Outcome<Vec<u8>> {
    let record = git(root, &["ls-tree", "-zl", revision, "--", path_arg])?;
    let record = std::str::from_utf8(&record).map_err(|_| "invalid")?;
    let (header, path) = record.split_once('\t').ok_or("invalid")?;
    let fields = header.split_whitespace().collect::<Vec<_>>();
    let [mode, "blob", oid, len] = fields.as_slice() else {
        return Err("invalid");
    };
    if !matches!(*mode, "100644" | "100755")
        || path.strip_suffix('\0') != Some(path_arg)
        || len.parse::<usize>().unwrap_or(usize::MAX) > 262144
    {
        return Err("invalid");
    }
    git(root, &["cat-file", "blob", oid])
}
