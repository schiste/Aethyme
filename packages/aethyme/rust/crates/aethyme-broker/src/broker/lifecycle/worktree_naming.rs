//! Choosing an unused path for a new worktree.

use super::*;

impl Broker {
    /// Whether a session row records `path` (as given or under the
    /// canonical root). An unreadable store counts as recorded.
    fn session_row_records_path(&self, path: &Path) -> bool {
        if crate::start_reservation::recorded_path_reuse_allowed() {
            return false;
        }
        let given = path.to_string_lossy().into_owned();
        let canonical = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name).to_string_lossy().into_owned());
        let mut candidates = vec![given.as_str()];
        if let Some(canonical) = canonical.as_deref()
            && canonical != given
        {
            candidates.push(canonical);
        }
        self.store
            .any_session_records_worktree(&candidates)
            .unwrap_or(true)
    }

    /// The directory for the checkout whose branch is `agent/<slug>`: named
    /// after the short name the caller chose, which is what they look for in
    /// `git worktree list`. The branch keeps the task's slug, because release
    /// checks and JJ workspace names are read from it. A short name that only
    /// repeats the slug's first words changes nothing, and one that another
    /// branch's slug already uses gets a number: the JJ fallback forgets a
    /// workspace by folder name.
    pub(in super::super) fn next_worktree_path(
        &self,
        slug: &str,
        short_name: Option<&str>,
        worktree_root: &Path,
    ) -> PathBuf {
        let named = short_name
            .filter(|name| name.chars().any(|ch| ch.is_ascii_alphanumeric()))
            .map(slugify)
            .filter(|name| {
                !slug
                    .strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            });
        let Some(name) = named else {
            return worktree_root.join(slug);
        };
        (0..1000)
            .map(|attempt| match attempt {
                0 => name.clone(),
                _ => format!("{name}-{}", attempt + 1),
            })
            .find(|folder| {
                let path = worktree_root.join(folder);
                !path.exists()
                    && self
                        .repo
                        .resolve_ref(&format!("refs/heads/agent/{folder}"))
                        .is_none()
                    && !crate::start_reservation::slug_is_reserved(&self.main_root, folder)
                    && !self.session_row_records_path(&path)
            })
            .map_or_else(
                || worktree_root.join(slug),
                |folder| worktree_root.join(folder),
            )
    }

    pub(in super::super) fn next_worktree_slug(&self, task: &str, worktree_root: &Path) -> String {
        let base = slugify(task);
        for attempt in 0..1000 {
            let slug = if attempt == 0 {
                base.clone()
            } else {
                format!("{base}-{}", attempt + 1)
            };
            let branch = format!("refs/heads/agent/{slug}");
            let worktree_path = worktree_root.join(&slug);
            // A reserved slug is taken even before its path or branch exists,
            // and so is a path any session row records, cleaned ones included:
            // lanes acting on that old row would otherwise reach the new
            // checkout while `worktree add` runs outside the lifecycle claim.
            if !worktree_path.exists()
                && self.repo.resolve_ref(&branch).is_none()
                && !crate::start_reservation::slug_is_reserved(&self.main_root, &slug)
                && !self.session_row_records_path(&worktree_path)
            {
                return slug;
            }
        }
        format!("{base}-{}", now_ms())
    }
}
