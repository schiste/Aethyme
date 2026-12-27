//! The files a pull request changes, from the provider.

use super::*;

/// Every file a pull request changes, from the paginated files endpoint.
///
/// `gh pr view --json files` stops at 100 files and never names a rename's
/// source. This endpoint reports both, up to its own limit of 3,000 files.
/// `None` when it could not be read, which callers must not take for "no
/// files".
pub(super) fn read_pull_request_files(
    root: &Path,
    repository: &str,
    pull_request: i64,
) -> Option<Vec<crate::ChangedFile>> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args([
            "api",
            "--paginate",
            &format!("repos/{repository}/pulls/{pull_request}/files?per_page=100"),
            "--jq",
            "[.[] | {filename, previous_filename, additions, deletions}]",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    parse_pull_request_files(&output.stdout)
}

/// One JSON array per page, in one stream. An entry without a name makes the
/// whole answer unreadable: skipping it would hide a path.
fn parse_pull_request_files(stdout: &[u8]) -> Option<Vec<crate::ChangedFile>> {
    let mut files = Vec::new();
    for page in serde_json::Deserializer::from_slice(stdout).into_iter::<Vec<serde_json::Value>>() {
        for file in page.ok()? {
            files.push(crate::ChangedFile {
                path: file["filename"].as_str()?.to_string(),
                old_path: file["previous_filename"].as_str().map(String::from),
                added: file["additions"].as_u64(),
                deleted: file["deletions"].as_u64(),
            });
        }
    }
    Some(files)
}

/// Every path these files touch, a rename's source and destination both: a
/// rule watching a path must see a file leave it.
pub(super) fn touched_paths(files: &[crate::ChangedFile]) -> Vec<String> {
    files
        .iter()
        .flat_map(|file| [Some(&file.path), file.old_path.as_ref()])
        .flatten()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_joined_and_a_rename_touches_both_paths() {
        let files = parse_pull_request_files(
            br#"[{"filename":"b \"q\".rs","previous_filename":"a/x.rs","additions":1,"deletions":2}]
[{"filename":"a/b.rs","previous_filename":null,"additions":0,"deletions":0}]"#,
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(touched_paths(&files), ["a/b.rs", "a/x.rs", "b \"q\".rs"]);
    }

    #[test]
    fn an_answer_that_cannot_be_read_whole_is_not_a_file_list() {
        assert_eq!(parse_pull_request_files(b"[]"), Some(Vec::new()));
        for unreadable in [
            &b"{\"message\":\"no\"}"[..],
            b"[{\"filename\":\"a\"}] [",
            b"[{\"additions\":1}]",
        ] {
            assert_eq!(parse_pull_request_files(unreadable), None);
        }
    }
}
