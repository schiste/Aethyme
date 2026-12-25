//! Hashing while proving the writers have stopped.

use super::*;

impl GitRepo {
    pub(super) fn working_tree_hash_with_quiescence(
        &self,
        writers_quiescent: &mut bool,
    ) -> Result<String, GitError> {
        let index_dir = self.git_common_dir()?.join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir).map_err(|source| GitError::Spawn {
            args: format!("create_dir_all {}", index_dir.display()),
            source,
        })?;
        let tmp = index_dir.join(format!(
            "index-{}-{}.tmp",
            std::process::id(),
            NEXT_PRIVATE_INDEX_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp_str = tmp.to_string_lossy().into_owned();
        let lock = tmp.with_file_name(format!(
            "{}.lock",
            tmp.file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default()
        ));
        let result = (|| {
            {
                let _span = crate::phase_telemetry::span("tree_hash_index_build");
                run_git_with_index_for_tree_hash(
                    &self.root,
                    &tmp_str,
                    &["read-tree", "HEAD"],
                    writers_quiescent,
                )?;
            }
            let tracked = index_entry_count(&tmp).unwrap_or(0);
            // Capture tracked edits and deletions first, including anything
            // intentionally tracked beneath a runtime path. Enumerate only
            // Git-visible untracked files for the second pass, then filter
            // broker runtime paths in memory. Negative pathspecs after `.`
            // can make Git report an ignored parent directory such as
            // `.aethyme` itself, even when every ignored runtime child is
            // excluded.
            {
                let _span = crate::phase_telemetry::span("tree_hash_tracked_rehash");
                run_git_with_index_for_tree_hash(
                    &self.root,
                    &tmp_str,
                    &["add", "-u", "--", "."],
                    writers_quiescent,
                )?;
            }
            let untracked = {
                let _span = crate::phase_telemetry::span("tree_hash_untracked_walk");
                run_git_bytes_with_index_for_tree_hash(
                    &self.root,
                    &tmp_str,
                    &["ls-files", "--others", "--exclude-standard", "-z"],
                    writers_quiescent,
                )?
            };
            let pathspecs = untracked_hash_pathspecs(&untracked)?;
            record_tree_hash_files(tracked, count_nul_records(&pathspecs));
            if !pathspecs.is_empty() {
                let _span = crate::phase_telemetry::span("tree_hash_untracked_add");
                let mut pathspec_file =
                    tempfile::NamedTempFile::new_in(&index_dir).map_err(|source| {
                        GitError::Spawn {
                            args: format!("create pathspec file in {}", index_dir.display()),
                            source,
                        }
                    })?;
                pathspec_file
                    .write_all(&pathspecs)
                    .map_err(|source| GitError::Spawn {
                        args: format!("write {}", pathspec_file.path().display()),
                        source,
                    })?;
                let pathspec_arg =
                    format!("--pathspec-from-file={}", pathspec_file.path().display());
                run_git_with_index_for_tree_hash(
                    &self.root,
                    &tmp_str,
                    &[
                        "--literal-pathspecs",
                        "add",
                        "-A",
                        &pathspec_arg,
                        "--pathspec-file-nul",
                    ],
                    writers_quiescent,
                )?;
            }
            let _span = crate::phase_telemetry::span("tree_hash_write_tree");
            run_git_with_index_for_tree_hash(
                &self.root,
                &tmp_str,
                &["write-tree"],
                writers_quiescent,
            )
        })();
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(lock);
        result
    }
}
