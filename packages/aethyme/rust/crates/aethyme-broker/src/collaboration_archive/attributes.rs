//! Refusing attributes that transform content.

use super::*;

/// Attributes that make a Git checkout differ from the committed bytes:
/// `filter` (Git LFS and any clean/smudge driver), `working-tree-encoding`
/// and `ident`. End-of-line conversion is not refused: it is a
/// materialization choice, and the archive restores the committed bytes.
const TRANSFORMING_ATTRIBUTES: &[&str] = &["filter", "working-tree-encoding", "ident"];

/// Refuse a tree any of whose paths has a transforming attribute, from the
/// tree's own `.gitattributes` (read at `commit`, not from the worktree),
/// `.git/info/attributes` or `core.attributesFile`. `git check-attr` reads
/// configuration and attribute files only; it runs no filter, hook or
/// fsmonitor (tested).
fn refuse_transforming_attributes(
    repo: &Path,
    commit: &CommitOid,
    paths: &[&[u8]],
) -> Result<(), ArchiveError> {
    let mut child = git(repo)
        .args([
            "check-attr",
            &format!("--source={}", commit.as_str()),
            "-z",
            "--stdin",
            "--all",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ArchiveError::Git {
            detail: format!("could not start git check-attr: {error}"),
        })?;
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path);
        input.push(0);
    }
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child
        .wait_with_output()
        .map_err(|error| ArchiveError::Git {
            detail: format!("git check-attr: {error}"),
        })?;
    let written = writer
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("the path writer panicked")));
    if !output.status.success() || written.is_err() {
        return Err(ArchiveError::Git {
            detail: format!(
                "git check-attr: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    let fields: Vec<&[u8]> = output.stdout.split(|b| *b == 0).collect();
    for triple in fields.chunks(3) {
        let [path, attribute, value] = triple else {
            continue;
        };
        let attribute = String::from_utf8_lossy(attribute);
        let value = String::from_utf8_lossy(value);
        if TRANSFORMING_ATTRIBUTES.contains(&attribute.as_ref())
            && value != "unset"
            && value != "unspecified"
        {
            let from_tree = attribute_set_by_tree(repo, commit, path, &attribute)?;
            return Err(ArchiveError::UnsupportedFilter {
                path: path.to_vec(),
                attribute: format!("{attribute}={value}"),
                from_tree,
            });
        }
    }
    Ok(())
}

/// Whether `commit`'s own tree sets `attribute` on `path`, ignoring
/// `info/attributes`, `core.attributesFile` and system attributes. Asked of a
/// scratch bare repository that borrows the source's objects through an
/// alternate (for this query only; nothing is retained through it) and has
/// no attribute files of its own.
fn attribute_set_by_tree(
    repo: &Path,
    commit: &CommitOid,
    path: &[u8],
    attribute: &str,
) -> Result<bool, ArchiveError> {
    let common = git_text(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let format = git_text(repo, &["rev-parse", "--show-object-format"])?;
    let scratch = tempfile::tempdir().map_err(|source| io(Path::new("scratch"), source))?;
    let bare = scratch.path().join("tree-only.git");
    let init = git(scratch.path())
        .args(["init", "-q", "--bare", &format!("--object-format={format}")])
        .arg(&bare)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| ArchiveError::Git {
            detail: format!("could not run git init: {error}"),
        })?;
    if !init.status.success() {
        return Err(ArchiveError::Git {
            detail: format!("git init: {}", String::from_utf8_lossy(&init.stderr).trim()),
        });
    }
    let alternates = bare.join("objects/info/alternates");
    std::fs::write(&alternates, format!("{common}/objects\n"))
        .map_err(|source| io(&alternates, source))?;
    let mut child = git(scratch.path())
        .arg(format!("--git-dir={}", bare.display()))
        .args(["-c", "core.attributesFile=/dev/null"])
        .env("GIT_ATTR_NOSYSTEM", "1")
        .args([
            "check-attr",
            &format!("--source={}", commit.as_str()),
            "-z",
            "--stdin",
            attribute,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ArchiveError::Git {
            detail: format!("could not start git check-attr: {error}"),
        })?;
    let mut input = path.to_vec();
    input.push(0);
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(&input)
        .map_err(|error| ArchiveError::Git {
            detail: format!("git check-attr: {error}"),
        })?;
    let output = child
        .wait_with_output()
        .map_err(|error| ArchiveError::Git {
            detail: format!("git check-attr: {error}"),
        })?;
    if !output.status.success() {
        return Err(ArchiveError::Git {
            detail: format!(
                "git check-attr: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    let fields: Vec<&[u8]> = output.stdout.split(|b| *b == 0).collect();
    Ok(fields.chunks(3).any(
        |triple| matches!(triple, [_, _, value] if *value != b"unset" && *value != b"unspecified"),
    ))
}

/// The file entries of `commit`'s tree, in Git order, after every refusal
/// the archive makes before reading a blob: gitlinks (160000) and any other
/// non-file mode, checkout-transforming attributes, and paths #652 rejects.
/// Shared by [`retain_snapshot_with`] and [`snapshot_of_commit`], so a
/// snapshot one names is one the other would retain.
pub(super) fn commit_entries(
    repo: &Path,
    reader: &mut ObjectReader,
    commit: &CommitOid,
) -> Result<Vec<TreeEntry>, ArchiveError> {
    let (kind, body) = reader.read_whole(commit.as_str())?;
    if kind != "commit" {
        return Err(ArchiveError::NotACommit {
            oid: commit.as_str().to_string(),
        });
    }
    let root = commit_tree(commit.as_str(), &body, reader.format)?;
    let mut tree = Vec::new();
    walk_tree(reader, &root, &mut tree)?;
    for entry in &tree {
        if EntryKind::from_git_mode(&entry.mode).is_err() {
            return Err(ArchiveError::UnsupportedEntry {
                path: entry.path.clone(),
                mode: entry.mode.clone(),
            });
        }
    }
    let paths: Vec<&[u8]> = tree.iter().map(|entry| entry.path.as_slice()).collect();
    refuse_transforming_attributes(repo, commit, &paths)?;
    // Validate paths before any blob is read.
    let provisional = tree
        .iter()
        .map(|entry| {
            SourceEntry::from_content_digest(
                entry.path.clone(),
                EntryKind::from_git_mode(&entry.mode).expect("checked above"),
                [0; 32],
            )
        })
        .collect::<Vec<_>>();
    SourceSnapshot::new(provisional)?;
    Ok(tree)
}
