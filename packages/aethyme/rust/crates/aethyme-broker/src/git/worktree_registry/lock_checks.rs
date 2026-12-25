//! Reading a lock from the registration on disk.

use super::*;

impl GitRepo {
    pub(in super::super) fn registered_worktree_admin(
        &self,
        worktree: &Path,
    ) -> Result<PathBuf, ()> {
        let worktree = worktree.canonicalize().map_err(|_| ())?;
        let pointer = worktree.join(".git");
        let text = fs::read_to_string(&pointer).map_err(|_| ())?;
        let admin = text
            .lines()
            .find_map(|line| line.strip_prefix("gitdir:"))
            .map(|value| PathBuf::from(value.trim()))
            .ok_or(())?;
        let admin = if admin.is_absolute() {
            admin
        } else {
            worktree.join(admin)
        };
        let admin = admin.canonicalize().map_err(|_| ())?;
        let registrations = self
            .git_common_dir()
            .map_err(|_| ())?
            .join("worktrees")
            .canonicalize()
            .map_err(|_| ())?;
        if admin.parent() != Some(registrations.as_path()) {
            return Err(());
        }
        let named = fs::read_to_string(admin.join("gitdir")).map_err(|_| ())?;
        if admin.join(named.trim()).canonicalize().map_err(|_| ())? != pointer {
            return Err(());
        }
        Ok(admin)
    }

    pub(in super::super) fn read_registration_lock(admin: &Path) -> Result<Option<String>, ()> {
        match fs::read_to_string(admin.join("locked")) {
            Ok(reason) => Ok(Some(reason.trim_end_matches(['\n', '\r']).to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(()),
        }
    }

    /// The lock reason of the registration naming `worktree`, found from the
    /// repository side (each `<common>/worktrees/<name>/gitdir`) when the
    /// checkout's own `.git` cannot name it, and read fresh from that
    /// registration's `locked` file: a lock placed a moment ago counts. No
    /// listing is involved, cached or not.
    pub(super) fn listed_worktree_lock_reason(&self, worktree: &Path) -> Option<String> {
        let wanted = worktree
            .canonicalize()
            .unwrap_or_else(|_| worktree.to_path_buf())
            .join(".git");
        let registrations = self.git_common_dir().ok()?.join("worktrees");
        for entry in fs::read_dir(&registrations).ok()?.filter_map(Result::ok) {
            let admin = entry.path();
            let Ok(named) = fs::read_to_string(admin.join("gitdir")) else {
                continue;
            };
            let named = admin.join(named.trim());
            let same = named == wanted
                || named
                    .canonicalize()
                    .is_ok_and(|resolved| resolved == wanted);
            if !same {
                continue;
            }
            return match fs::read_to_string(admin.join("locked")) {
                Ok(reason) => Some(reason.trim_end_matches(['\n', '\r']).to_string()),
                Err(_) => None,
            };
        }
        None
    }
}
