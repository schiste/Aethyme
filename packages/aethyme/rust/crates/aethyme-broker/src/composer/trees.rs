//! Writing and materializing Git trees.

use super::*;

/// Write the candidate as Git objects in `repo`: blobs, trees and one commit
/// whose only parent is the baseline. No ref, index or worktree changes.
pub(super) fn materialize(
    reader: &mut Reader<'_>,
    repo: &Path,
    scratch: &Path,
    baseline: &RetainedSnapshot,
    baseline_entries: &Entries,
    entries: &Entries,
) -> Result<(String, CommitOid), ComposeError> {
    let parent = baseline.commit.as_str();
    let existing = repo_git(
        repo,
        &["cat-file", "-e", &format!("{parent}^{{commit}}")],
        None,
    );
    if existing.is_err() {
        return Err(ComposeError::Git(format!(
            "baseline commit {parent} is not in {}",
            repo.display()
        )));
    }
    // Blobs the baseline commit already has are reused; the final snapshot
    // check proves the reuse right.
    let listed = repo_git(repo, &["ls-tree", "-r", "-z", "--full-tree", parent], None)?;
    let mut known: HashMap<Vec<u8>, String> = HashMap::new();
    for record in listed.split(|byte| *byte == 0).filter(|r| !r.is_empty()) {
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let header = String::from_utf8_lossy(&record[..tab]);
        if let Some(oid) = header.split(' ').nth(2) {
            known.insert(record[tab + 1..].to_vec(), oid.to_string());
        }
    }

    let tree = materialize_tree(reader, repo, scratch, baseline_entries, &known, entries)?;
    let commit = repo_git_env(
        repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            parent,
            "-m",
            "chore(composer): composition candidate",
        ],
    )?;
    Ok((tree, CommitOid::parse(&text_of(&commit))?))
}

/// Shared raw CAS-to-Git tree writer. Candidate composition can reuse exact
/// baseline blobs; a standalone generation passes an empty known baseline.
pub(super) fn materialize_tree(
    reader: &mut Reader<'_>,
    repo: &Path,
    scratch: &Path,
    baseline_entries: &Entries,
    known: &HashMap<Vec<u8>, String>,
    entries: &Entries,
) -> Result<String, ComposeError> {
    // Blobs the baseline lacks are written in one hash-object, and the
    // tree in one index: a fixed number of processes, whatever the size.
    let blobs = scratch.join("blobs");
    std::fs::create_dir_all(&blobs).map_err(|source| io(&blobs, source))?;
    let mut oids: BTreeMap<Vec<u8>, (EntryKind, String)> = BTreeMap::new();
    let mut pending: Vec<(Vec<u8>, EntryKind, PathBuf)> = Vec::new();
    let mut written: HashMap<[u8; 32], PathBuf> = HashMap::new();
    for (path, (kind, digest)) in entries {
        if baseline_entries.get(path) == Some(&(*kind, *digest))
            && let Some(oid) = known.get(path)
        {
            oids.insert(path.clone(), (*kind, oid.clone()));
            continue;
        }
        let file = match written.get(digest) {
            Some(file) => file.clone(),
            None => {
                let file = blobs.join(written.len().to_string());
                let bytes = reader.blob(digest)?;
                std::fs::write(&file, &bytes).map_err(|source| io(&file, source))?;
                written.insert(*digest, file.clone());
                file
            }
        };
        pending.push((path.clone(), *kind, file));
    }
    if !pending.is_empty() {
        let mut paths = Vec::new();
        for (_, _, file) in &pending {
            paths.extend_from_slice(file.as_os_str().as_encoded_bytes());
            paths.push(b'\n');
        }
        let output = run(
            collaboration_archive::git(repo).args([
                "hash-object",
                "-w",
                "--no-filters",
                "--stdin-paths",
            ]),
            Some(&paths),
        )?;
        let hashed: Vec<String> = String::from_utf8_lossy(&output)
            .lines()
            .map(str::to_string)
            .collect();
        if hashed.len() != pending.len() {
            return Err(ComposeError::Git(format!(
                "hash-object wrote {} of {} blobs",
                hashed.len(),
                pending.len()
            )));
        }
        for ((path, kind, _), oid) in pending.into_iter().zip(hashed) {
            oids.insert(path, (kind, oid));
        }
    }
    write_tree(repo, scratch, &oids)
}

/// Write `entries` as one tree through a private index file, leaving the
/// repository's own index alone.
fn write_tree(
    repo: &Path,
    scratch: &Path,
    entries: &BTreeMap<Vec<u8>, (EntryKind, String)>,
) -> Result<String, ComposeError> {
    let index = scratch.join("index");
    let mut lines: Vec<u8> = Vec::new();
    for (path, (kind, oid)) in entries {
        lines.extend_from_slice(format!("{} {oid}\t", kind.git_mode()).as_bytes());
        lines.extend_from_slice(path);
        lines.push(0);
    }
    run(
        collaboration_archive::git(repo)
            .env("GIT_INDEX_FILE", &index)
            .args(["update-index", "-z", "--add", "--index-info"]),
        Some(&lines),
    )?;
    let output = run(
        collaboration_archive::git(repo)
            .env("GIT_INDEX_FILE", &index)
            .args(["write-tree"]),
        None,
    )?;
    Ok(text_of(&output))
}

pub(super) fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_string()
}
