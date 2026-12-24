//! Questions about the files of the checkout.

use super::*;

impl<'a> Tree<'a> {
    pub(in crate::path_references) fn load(repo: &'a Path) -> Self {
        let tracked = Command::new("git")
            .args(["ls-files", "-z", "--cached"])
            .current_dir(repo)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| {
                output
                    .stdout
                    .split(|byte| *byte == 0)
                    .filter(|entry| !entry.is_empty())
                    .map(|entry| String::from_utf8_lossy(entry).into_owned())
                    .collect()
            });
        Self { repo, tracked }
    }

    pub(in crate::path_references) fn is_file(&self, path: &str) -> bool {
        match &self.tracked {
            Some(tracked) => tracked.contains(path),
            None => self.repo.join(path).is_file(),
        }
    }

    /// A tracked file, or a directory holding one.
    pub(in crate::path_references) fn exists(&self, path: &str) -> bool {
        let path = path.trim_end_matches('/');
        if path.is_empty() || path == "." {
            return true;
        }
        match &self.tracked {
            Some(tracked) => {
                let prefix = format!("{path}/");
                tracked.contains(path)
                    || tracked
                        .range(prefix.clone()..)
                        .next()
                        .is_some_and(|first| first.starts_with(&prefix))
            }
            None => self.repo.join(path).exists(),
        }
    }

    pub(in crate::path_references) fn glob_matches_anything(&self, pattern: &str) -> bool {
        let pattern = pattern.trim_end_matches('/');
        match &self.tracked {
            Some(tracked) => tracked.iter().any(|file| {
                // A pattern naming a directory matches any file beneath it.
                let mut candidate = file.as_str();
                loop {
                    if glob_match(pattern, candidate) {
                        return true;
                    }
                    match candidate.rsplit_once('/') {
                        Some((parent, _)) => candidate = parent,
                        None => return false,
                    }
                }
            }),
            // Without an index there is no cheap listing; do not guess.
            None => true,
        }
    }
}
