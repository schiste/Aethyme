//! Resolving a name to a commit.

use super::*;

impl InProcess {
    /// The commit `spec` names, by Git's lookup rules, peeled through tags.
    pub(super) fn commit_id(&self, spec: &str) -> Result<gix::ObjectId, Fallback> {
        let id = match classify(spec)? {
            Spec::Id(id) => id,
            Spec::Name(name) => self.resolve_name(name)?,
        };
        self.peel_to_commit(id)
    }

    pub(super) fn resolve_name(&self, name: &str) -> Result<gix::ObjectId, Fallback> {
        if name != "HEAD" && !name.starts_with("refs/") {
            self.require_no_root_file(name)?;
        }
        for (index, candidate) in candidates(name).iter().enumerate() {
            // A one-level `<name>` that is not `HEAD` is read by Git as a file
            // in the Git directory, which `require_no_root_file` ruled out.
            if index == 0 && name != "HEAD" && !name.starts_with("refs/") {
                continue;
            }
            if let Some(reference) = self.exact_reference(candidate)? {
                return self.follow(reference);
            }
        }
        Err(Fallback::NotFound)
    }

    /// Git reads a non-`refs/` candidate from the Git directory or the common
    /// directory; gitoxide does not. Any file there leaves the name to Git.
    fn require_no_root_file(&self, name: &str) -> Result<(), Fallback> {
        for dir in [self.repo.git_dir(), self.repo.common_dir()] {
            match std::fs::symlink_metadata(dir.join(name)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(Fallback::RootFileShadow),
            }
        }
        Ok(())
    }

    /// The ref named exactly `name`. gitoxide's lookup also tries the other
    /// rule prefixes, so a match under a different name is not this one.
    pub(super) fn exact_reference(
        &self,
        name: &str,
    ) -> Result<Option<gix::Reference<'_>>, Fallback> {
        let found = self
            .repo
            .try_find_reference(name)
            .map_err(|_| Fallback::Gix)?;
        let Some(reference) = found.filter(|reference| {
            let found: &[u8] = reference.name().as_bstr().as_ref();
            found == name.as_bytes()
        }) else {
            return Ok(None);
        };
        self.require_well_formed_loose(name)?;
        Ok(Some(reference))
    }
}
