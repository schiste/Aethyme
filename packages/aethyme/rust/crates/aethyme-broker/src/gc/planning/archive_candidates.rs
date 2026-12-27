//! Which recovery archives a plan lists.

use super::*;

impl Broker {
    /// Recovery archives `gc plan` may propose, plus the inventory of every
    /// archive under this repository's archive directory.
    ///
    /// Never autonomous: an archive exists because its work was not proved to
    /// have landed, so each one is only ever a reviewed candidate. It becomes
    /// one when its commits have since landed and it holds no uncommitted
    /// changes (nothing in it is unique), or once it is older than
    /// `recovery_archive_days`. `0` keeps every archive and proposes none.
    pub(in super::super) fn recovery_archive_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        scan: crate::SizeScan,
        deadline: Option<std::time::Instant>,
    ) -> Result<
        (
            Vec<GcRecoveryArchiveCandidate>,
            Option<RecoveryArchiveInventory>,
            bool,
        ),
        BrokerOpError,
    > {
        // Resolving the archive location depends on the repository worktree
        // key. Once this report's budget is exhausted, do not start that Git
        // lookup merely to return an inventory the caller must defer.
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Ok((Vec::new(), None, false));
        }
        let archive_scan = if let Some(deadline) = deadline {
            // Both archive directories (the pool-side one and the host state
            // one): any entry defers the whole archive set to `--full-scan`.
            let mut roots = vec![self.recovery_archive_root()?];
            roots.extend(self.pool_recovery_archive_root(false));
            roots.extend(self.storage_recovery_archive_dirs());
            for root in roots {
                if std::time::Instant::now() >= deadline {
                    return Ok((Vec::new(), None, false));
                }
                match std::fs::symlink_metadata(&root) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                    _ => return Ok((Vec::new(), None, false)),
                }
                match std::fs::read_dir(&root) {
                    Ok(mut entries) => match entries.next() {
                        None => continue,
                        // Verifying a recovery archive can hash a bundle up
                        // to 1 GiB. Keep the default plan bounded by deferring
                        // the entire archive set; `--full-scan` performs the
                        // exhaustive ownership and integrity checks.
                        Some(_) => return Ok((Vec::new(), None, false)),
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return Ok((Vec::new(), None, false)),
                }
            }
            return Ok((Vec::new(), None, true));
        } else {
            self.recovery_archives()?
        };
        let crate::cleanup_resolve::RecoveryArchiveScan {
            root,
            owned,
            unowned,
            ..
        } = archive_scan;
        if owned.is_empty() && unowned.is_empty() {
            return Ok((Vec::new(), None, true));
        }
        let size = |path: &Path| {
            if scan.measures() {
                directory_size_without_following_links(path).unwrap_or(0)
            } else {
                0
            }
        };
        let mut inventory = RecoveryArchiveInventory {
            root: root.to_string_lossy().into_owned(),
            count: owned.len() + unowned.len(),
            ..RecoveryArchiveInventory::default()
        };
        let mut candidates = Vec::new();
        let mut complete = true;
        for archive in &owned {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            let bytes = size(&archive.path);
            inventory.estimated_bytes = inventory.estimated_bytes.saturating_add(bytes);
            inventory.oldest_created_at_ms = Some(
                inventory
                    .oldest_created_at_ms
                    .map_or(archive.created_at_ms, |oldest| {
                        oldest.min(archive.created_at_ms)
                    }),
            );
            if let Some((landed, reason)) =
                recovery_archive_disposition(self, archive, policy, age_anchor_ms)
            {
                candidates.push(GcRecoveryArchiveCandidate {
                    path: archive.path.to_string_lossy().into_owned(),
                    session_id: archive.session_id,
                    head: archive.head.clone(),
                    created_at_ms: archive.created_at_ms,
                    landed,
                    estimated_bytes: bytes,
                    reason,
                });
            }
        }
        for (path, reason) in &unowned {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            inventory.estimated_bytes = inventory.estimated_bytes.saturating_add(size(path));
            inventory
                .unowned
                .push(format!("{}: {reason}", path.to_string_lossy()));
        }
        candidates.sort_by(|left, right| left.path.cmp(&right.path));
        Ok((candidates, Some(inventory), complete))
    }
}
