//! Sharing one file.

use super::*;

impl Pass {
    pub(super) fn share_file(
        &mut self,
        path: &Path,
        metadata: &fs::Metadata,
    ) -> io::Result<Shared> {
        let digest = timed(&mut self.spent.hash, || sha256_file(path))?;
        // A file rewritten while it was hashed keeps its own copy.
        let after = fs::symlink_metadata(path)?;
        if !same_file_state(metadata, &after) {
            return Ok(Shared::LeftAlone);
        }
        let bucket = self.pool.join(&digest[..2]);
        package_store::ensure_real_directory(&bucket)?;
        let entry = bucket.join(&digest);
        match fs::symlink_metadata(&entry) {
            Ok(pooled)
                if pooled.is_file()
                    && !pooled.file_type().is_symlink()
                    && pooled.len() == metadata.len() =>
            {
                if !self.entry_matches_its_name(&entry, &digest, &pooled)? {
                    return Ok(Shared::LeftAlone);
                }
                let parent = path
                    .parent()
                    .ok_or_else(|| io::Error::other("an output file has no parent directory"))?;
                let temporary = self.temporary_name(parent);
                let replaced = timed(&mut self.spent.replace, || {
                    replace_with_pooled(&entry, &pooled, &temporary, path, metadata)
                });
                if !matches!(replaced, Ok(true)) {
                    remove_temporary(&temporary);
                }
                replaced.map(|replaced| {
                    if replaced {
                        Shared::FromPool
                    } else {
                        Shared::LeftAlone
                    }
                })
            }
            Ok(_) => Err(io::Error::other(format!(
                "{} is not a pooled file of the expected size",
                entry.display()
            ))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let temporary = self.temporary_name(&bucket);
                let added = timed(&mut self.spent.add, || {
                    add_to_pool(path, &temporary, &entry, &digest)
                });
                if !matches!(added, Ok(true)) {
                    remove_temporary(&temporary);
                }
                match added {
                    Ok(true) => {
                        if let Some(identity) = fs::symlink_metadata(&entry)
                            .ok()
                            .as_ref()
                            .and_then(EntryIdentity::of)
                        {
                            self.entries.published(&digest, identity);
                        }
                        Ok(Shared::IntoPool)
                    }
                    // The file changed between hashing and cloning: nothing
                    // was published and the file keeps its own copy.
                    Ok(false) => Ok(Shared::LeftAlone),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Whether the pool `entry`, found as `pooled`, holds the bytes its name
    /// `digest` promises. It is hashed unless this pass or the record of an
    /// earlier one hashed exactly this file state. An entry that does not
    /// match is removed and counted, so no later preparation clones it either.
    fn entry_matches_its_name(
        &mut self,
        entry: &Path,
        digest: &str,
        pooled: &fs::Metadata,
    ) -> io::Result<bool> {
        let identity = EntryIdentity::of(pooled);
        match identity.and_then(|identity| self.entries.known(digest, &identity)) {
            Some(KnownFrom::ThisPass) => return Ok(true),
            Some(KnownFrom::Record) => {
                self.report.pool_entries_verified_by_record += 1;
                self.report.pool_bytes_verified_by_record += pooled.len();
                return Ok(true);
            }
            None => {}
        }
        let now_ms = super::super::now_ms();
        self.report.pool_entries_hashed += 1;
        self.report.pool_bytes_hashed += pooled.len();
        if timed(&mut self.spent.verify, || sha256_file(entry))? == digest {
            if let Some(identity) = identity
                && fs::symlink_metadata(entry)
                    .ok()
                    .as_ref()
                    .and_then(EntryIdentity::of)
                    == Some(identity)
            {
                self.entries.verified(digest, identity, now_ms);
            }
            return Ok(true);
        }
        self.entries.rejected(digest);
        self.report.pool_entries_rejected += 1;
        if let Err(error) = fs::remove_file(entry)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "warning: aethyme could not remove the mismatched pool entry {}: {error}",
                entry.display()
            );
        }
        Ok(false)
    }
}
