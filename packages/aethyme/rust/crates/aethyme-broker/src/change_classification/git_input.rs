//! Reading numstat and generated-file attributes.

use super::*;

/// Parse `git diff --numstat -z` output.
///
/// With `-z` each record is `added\tdeleted\tpath\0`, and a rename is
/// `added\tdeleted\t\0old\0new\0`; the new path is the one that counts. A
/// binary file reports `-` for both counts.
pub fn parse_numstat_z(output: &str) -> Vec<ChangedFile> {
    let mut files = Vec::new();
    let mut fields = output.split('\0');
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (path, old_path) = if path.is_empty() {
            // Rename: the old path, then the new one.
            let old = fields.next().map(String::from);
            match fields.next() {
                Some(new) => (new.to_string(), old),
                None => continue,
            }
        } else {
            (path.to_string(), None)
        };
        files.push(ChangedFile {
            path,
            old_path,
            added: added.parse().ok(),
            deleted: deleted.parse().ok(),
        });
    }
    files
}

/// Paths the BASE commit's `.gitattributes` marks `linguist-generated`.
///
/// Read from `base`, never from the change's own head: a pull request that
/// adds or edits `.gitattributes` to mark its own files generated must not be
/// able to shrink its size and tier. The base tree is loaded into a temporary
/// index and queried with `check-attr --cached`, which works on every Git the
/// broker supports (`--source` needs 2.40, above `MINIMUM_GIT_VERSION`).
///
/// `None` means the base attributes could not be read. The caller then counts
/// every file toward the size -- the safe direction -- and reports the input
/// as unknown so nothing relaxes review on it.
pub fn linguist_generated_paths(
    root: &Path,
    base: &str,
    paths: &[String],
) -> Option<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    if paths.is_empty() {
        return Some(found);
    }
    let index_dir = tempfile::tempdir().ok()?;
    let index = index_dir.path().join("base-index");
    let read_tree = crate::git::git_command()
        .current_dir(root)
        .env("GIT_INDEX_FILE", &index)
        .args(["read-tree", base])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    if !read_tree.success() {
        return None;
    }
    let mut command = crate::git::git_command();
    command
        .current_dir(root)
        .env("GIT_INDEX_FILE", &index)
        .args([
            "check-attr",
            "--cached",
            "-z",
            "--stdin",
            "linguist-generated",
        ]);
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let max_output_bytes = input.len().checked_add(paths.len().checked_mul(64)?)?;
    let output = run_child_with_input(command, input, max_output_bytes).ok()?;
    if !output.status.success() {
        return None;
    }
    // `-z` output is `path\0attribute\0value\0` per path.
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = text.split('\0').collect();
    for record in fields.chunks(3) {
        if let [path, _attribute, value] = record
            && matches!(*value, "set" | "true")
        {
            found.insert((*path).to_string());
        }
    }
    Some(found)
}
