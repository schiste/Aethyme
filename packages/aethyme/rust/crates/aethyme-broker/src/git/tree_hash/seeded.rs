//! Hashing from a copy of the checkout's index.

use super::*;

impl GitRepo {
    pub(in super::super) fn seeded_working_tree_hash(
        &self,
        writers_quiescent: &mut bool,
    ) -> Result<String, SeedFallback> {
        if std::env::var_os(TREE_HASH_SEED_ENV).is_some_and(|value| value == "off") {
            return Err(SeedFallback::SwitchedOff);
        }
        if !filesystem_keeps_ctime_and_inode(&self.root) {
            return Err(SeedFallback::FsUntrusted);
        }
        let _span = crate::phase_telemetry::span("tree_hash_seeded_total");
        let index_dir = self
            .git_common_dir()
            .map_err(|_| SeedFallback::Unreadable)?
            .join("aethyme-broker/indexes");
        std::fs::create_dir_all(&index_dir).map_err(|_| SeedFallback::Unreadable)?;
        let tmp = index_dir.join(format!(
            "index-{}-{}.seed.tmp",
            std::process::id(),
            NEXT_PRIVATE_INDEX_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let lock = tmp.with_file_name(format!(
            "{}.lock",
            tmp.file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default()
        ));
        let result = self.seeded_working_tree_hash_in(&index_dir, &tmp, writers_quiescent);
        // Best effort, as for the full hash's private index: a leftover is a
        // stray file in the broker's index directory, never broker state.
        std::fs::remove_file(&tmp).ok();
        std::fs::remove_file(lock).ok();
        result
    }

    fn seeded_working_tree_hash_in(
        &self,
        index_dir: &Path,
        tmp: &Path,
        writers_quiescent: &mut bool,
    ) -> Result<String, SeedFallback> {
        let tmp_str = tmp.to_string_lossy().into_owned();
        let git = |args: &[&str], quiescent: &mut bool| -> Result<Vec<u8>, SeedFallback> {
            let mut full: Vec<&str> = SEEDED_GIT_CONFIG.to_vec();
            full.extend_from_slice(args);
            run_git_bytes_with_index_for_tree_hash(&self.root, &tmp_str, &full, quiescent)
                .map_err(|_| SeedFallback::GitFailed)
        };
        {
            let _span = crate::phase_telemetry::span("tree_hash_seed_index");
            let index = run_git(&self.root, &["rev-parse", "--git-path", "index"])
                .map_err(|_| SeedFallback::Unreadable)?;
            let index = {
                let path = PathBuf::from(index.trim());
                if path.is_absolute() {
                    path
                } else {
                    self.root.join(path)
                }
            };
            copy_index_with_its_timestamp(&index, tmp)?;
        }
        // Entries that differ from HEAD (staged edits, additions, removals)
        // are put back to HEAD's version, so only they lose their stat data
        // and every other entry keeps its; the `write-tree` check below then
        // proves the seeded index names exactly HEAD's tree.
        {
            let _span = crate::phase_telemetry::span("tree_hash_seed_staged_repair");
            repair_staged_entries(&git, writers_quiescent)?;
        }
        let checks = crate::phase_telemetry::span("tree_hash_seed_checks");
        // Entry flags: an assume-unchanged (lowercase tag) or skip-worktree
        // (`S`) entry is never refreshed by `add -u`.
        let listed = git(&["ls-files", "-v", "-z"], writers_quiescent)?;
        let mut paths: Vec<u8> = Vec::with_capacity(listed.len());
        let mut tracked = 0_u64;
        for record in listed
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
        {
            let (Some(tag), Some(b' ')) = (record.first(), record.get(1)) else {
                return Err(SeedFallback::GitFailed);
            };
            if tag.is_ascii_lowercase() || *tag == b'S' {
                return Err(SeedFallback::EntryFlags);
            }
            paths.extend_from_slice(&record[2..]);
            paths.push(0);
            tracked += 1;
        }
        // Staged content: the seeded index must name exactly HEAD's tree.
        let index_tree = git(&["write-tree"], writers_quiescent)?;
        let head_tree = run_git(&self.root, &["rev-parse", "HEAD^{tree}"])
            .map_err(|_| SeedFallback::GitFailed)?;
        if String::from_utf8_lossy(&index_tree).trim() != head_tree.trim() {
            return Err(SeedFallback::IndexNotHead);
        }
        // Content conversion: with any of these, a file Git checked out can
        // re-hash to a different blob than the one recorded.
        let autocrlf = run_git(&self.root, &["config", "--get", "core.autocrlf"]).ok();
        if autocrlf
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty() && value != "false")
        {
            return Err(SeedFallback::ContentConversion);
        }
        if tracked > 0 && attributes_convert_content(&self.root, &tmp_str, &paths)? {
            return Err(SeedFallback::ContentConversion);
        }
        drop(checks);
        {
            let _span = crate::phase_telemetry::span("tree_hash_tracked_rehash");
            git(&["add", "-u", "--", "."], writers_quiescent)?;
        }
        let untracked = {
            let _span = crate::phase_telemetry::span("tree_hash_untracked_walk");
            git(
                &["ls-files", "--others", "--exclude-standard", "-z"],
                writers_quiescent,
            )?
        };
        let pathspecs =
            untracked_hash_pathspecs(&untracked).map_err(|_| SeedFallback::GitFailed)?;
        record_tree_hash_files(tracked, count_nul_records(&pathspecs));
        if !pathspecs.is_empty() {
            let _span = crate::phase_telemetry::span("tree_hash_untracked_add");
            let mut pathspec_file =
                tempfile::NamedTempFile::new_in(index_dir).map_err(|_| SeedFallback::Unreadable)?;
            pathspec_file
                .write_all(&pathspecs)
                .map_err(|_| SeedFallback::Unreadable)?;
            let pathspec_arg = format!("--pathspec-from-file={}", pathspec_file.path().display());
            git(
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
        let tree = git(&["write-tree"], writers_quiescent)?;
        let tree = String::from_utf8_lossy(&tree).trim().to_string();
        if tree.is_empty() {
            return Err(SeedFallback::GitFailed);
        }
        Ok(tree)
    }
}
