//! Emptying one open directory.

use super::*;

pub(super) fn drain_directory<F, M>(
    pinned: &PinnedTreeRemoval,
    keep_until_last: Option<&CString>,
    deadline: Option<Instant>,
    before_directory_open: &mut F,
    before_mutation: &mut M,
    entries_reclaimed: &mut usize,
    observed_regular_bytes: &mut u64,
) -> io::Result<TreeRemoval>
where
    F: FnMut() -> io::Result<()>,
    M: FnMut() -> io::Result<()>,
{
    let root_fd = pinned.root.as_raw_fd();
    let mut stack = vec![DirectoryFrame {
        _directory: None,
        directory_fd: root_fd,
        binding: None,
        entries: DirectoryEntries::open(root_fd)?,
    }];
    let mut bindings = Vec::new();
    // Unlinks since the ancestors' identities were last re-checked, in
    // the listing-type mode.
    let mut unchecked_unlinks = 0_u32;
    // When the ancestors were last re-checked, in the listing-type mode.
    let mut checked_at = Instant::now();

    loop {
        let next_entry = stack
            .last_mut()
            .expect("the root directory frame remains until completion")
            .entries
            .next_entry()?;
        let Some((name, listed)) = next_entry else {
            if stack.len() == 1 {
                return Ok(TreeRemoval::Complete);
            }

            let frame = stack.pop().expect("nested frame was just observed");
            let binding = frame
                .binding
                .expect("every nested directory frame has a parent binding");
            bindings.pop();
            let parent_fd = stack
                .last()
                .expect("the root frame remains below each nested frame")
                .directory_fd;
            // Unattended removal is paced here; foreground callers have
            // no pacer installed and pass straight through. A refusal
            // stops resumably, exactly like an expired deadline.
            if !super::super::super::unattended_pacing::before_unattended_unlink(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
            before_mutation()?;
            ensure_bindings(pinned, &bindings)?;
            unchecked_unlinks = 0;
            checked_at = Instant::now();
            ensure_named_directory(binding.parent_fd, &binding.name, binding.identity)?;
            match unlink_at(parent_fd, &binding.name, true) {
                Ok(()) => {
                    *entries_reclaimed = entries_reclaimed.saturating_add(1);
                    super::super::super::unattended_pacing::after_unattended_unlink(0);
                }
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                Err(error) => return Err(error),
            }
            // As before, a pass buys one attempted unlink before
            // consulting its budget.
            if super::super::super::check_deadline(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
            continue;
        };
        if name == OsStr::new(".") || name == OsStr::new("..") {
            continue;
        }
        let c_name = c_name(&name)?;
        if stack.len() == 1
            && keep_until_last.is_some_and(|keep| keep.as_bytes() == c_name.as_bytes())
        {
            continue;
        }

        let directory_fd = stack
            .last()
            .expect("the root directory frame remains until completion")
            .directory_fd;
        let listed = if pinned.trust_listing_types {
            effective_listed_kind(listed)
        } else {
            ListedKind::Unknown
        };
        if listed == ListedKind::NonDirectory {
            // The listing says it is not a directory: unlink it without
            // a prior `fstatat`. A directory there now refuses a plain
            // unlink (EISDIR, or EPERM on macOS) and is classified below.
            if !super::super::super::unattended_pacing::before_unattended_unlink(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
            before_mutation()?;
            unchecked_unlinks = unchecked_unlinks.saturating_add(1);
            if unchecked_unlinks >= super::super::LISTED_TYPE_BINDING_CHECK_EVERY
                || checked_at.elapsed() >= super::super::LISTED_TYPE_BINDING_CHECK_INTERVAL
            {
                ensure_bindings(pinned, &bindings)?;
                unchecked_unlinks = 0;
                checked_at = Instant::now();
            }
            match unlink_at(directory_fd, &c_name, false) {
                Ok(()) => {
                    *entries_reclaimed = entries_reclaimed.saturating_add(1);
                    super::super::super::unattended_pacing::after_unattended_unlink(0);
                    if super::super::super::check_deadline(deadline) {
                        return Ok(TreeRemoval::Interrupted);
                    }
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if super::super::super::check_deadline(deadline) {
                        return Ok(TreeRemoval::Interrupted);
                    }
                    continue;
                }
                Err(error) if unlink_refused_as_directory(&error) => {}
                Err(error) => return Err(error),
            }
        }
        // Classified by the listing as a directory, or by `fstatat`.
        let observed = if listed == ListedKind::Directory {
            None
        } else {
            let Some(observed) = stat_at(directory_fd, &c_name)? else {
                continue;
            };
            Some(observed)
        };
        if observed
            .as_ref()
            .is_none_or(|observed| observed.is_directory)
        {
            before_directory_open()?;
            ensure_bindings(pinned, &bindings)?;
            unchecked_unlinks = 0;
            checked_at = Instant::now();
            // `O_NOFOLLOW | O_DIRECTORY`: a symlink or a non-directory
            // there now is refused, never followed.
            let child = open_directory_at(directory_fd, &c_name)?;
            let metadata = child.metadata()?;
            let opened = TreeObjectIdentity {
                device: metadata.dev(),
                inode: metadata.ino(),
            };
            if observed
                .as_ref()
                .is_some_and(|observed| opened != observed.identity)
            {
                return Err(changed_entry_error());
            }
            if opened.device != pinned.object_identity.device
                || filesystem_identity(child.as_raw_fd())? != pinned.filesystem_identity
                || mount_identity(child.as_raw_fd())? != pinned.mount_identity
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "refusing to cross a filesystem boundary during tree removal",
                ));
            }

            let child_binding = DirectoryBinding {
                parent_fd: directory_fd,
                name: c_name.clone(),
                identity: opened,
            };
            let child_fd = child.as_raw_fd();
            let entries = DirectoryEntries::open(child_fd)?;
            if super::super::super::check_deadline(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
            bindings.push(child_binding.clone());
            stack.push(DirectoryFrame {
                _directory: Some(child),
                directory_fd: child_fd,
                binding: Some(child_binding),
                entries,
            });
        } else {
            let observed = observed.expect("only a listed directory skips the stat");
            if pinned.refuse_special_nodes && !observed.is_regular && !observed.is_symlink {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "refusing to remove a special cache entry",
                ));
            }
            if !super::super::super::unattended_pacing::before_unattended_unlink(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
            before_mutation()?;
            ensure_bindings(pinned, &bindings)?;
            ensure_named_entry(directory_fd, &c_name, observed.identity)?;
            match unlink_at(directory_fd, &c_name, false) {
                Ok(()) => {
                    *entries_reclaimed = entries_reclaimed.saturating_add(1);
                    let logical_bytes = if observed.is_regular {
                        observed.logical_bytes
                    } else {
                        0
                    };
                    *observed_regular_bytes = observed_regular_bytes.saturating_add(logical_bytes);
                    super::super::super::unattended_pacing::after_unattended_unlink(logical_bytes);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            // As before, a pass buys one attempted unlink before
            // consulting its budget.
            if super::super::super::check_deadline(deadline) {
                return Ok(TreeRemoval::Interrupted);
            }
        }
    }
}

/// A plain unlink refused because the entry is a directory: `EISDIR`
/// (Linux) or `EPERM` (macOS, and also a locked file; either way the
/// entry is classified by `fstatat` and handled as before).
pub(super) fn unlink_refused_as_directory(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(code) if code == libc::EISDIR || code == libc::EPERM)
}
