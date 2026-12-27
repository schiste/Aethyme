//! Loose references and symbolic chains.

use super::*;

impl InProcess {
    /// gitoxide accepts an object id followed by garbage in a loose ref; Git
    /// treats anything but whitespace after the id as a broken ref and skips
    /// the candidate. Only the two forms Git accepts are answered here.
    pub(super) fn require_well_formed_loose(&self, name: &str) -> Result<(), Fallback> {
        let dir = if name.starts_with("refs/") {
            self.repo.common_dir()
        } else {
            self.repo.git_dir()
        };
        let path = dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(metadata) if metadata.is_dir() => return Ok(()),
            Ok(metadata) if metadata.is_file() && metadata.len() <= 4096 => {}
            _ => return Err(Fallback::BrokenRef),
        }
        let contents = match std::fs::read(&path) {
            Ok(contents) => contents,
            // Packed meanwhile: the packed-refs guard decides.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Fallback::BrokenRef),
        };
        if well_formed_loose_ref(&contents) {
            Ok(())
        } else {
            Err(Fallback::BrokenRef)
        }
    }

    /// Follow symbolic refs to an object id: the named ref plus at most
    /// [`MAX_SYMREF_HOPS`] more reads, Git's five in total.
    pub(super) fn follow<'repo>(
        &'repo self,
        mut reference: gix::Reference<'repo>,
    ) -> Result<gix::ObjectId, Fallback> {
        for hop in 0..=MAX_SYMREF_HOPS {
            let target = match reference.target() {
                gix::refs::TargetRef::Object(id) => return Ok(id.to_owned()),
                gix::refs::TargetRef::Symbolic(_) if hop == MAX_SYMREF_HOPS => break,
                gix::refs::TargetRef::Symbolic(name) => {
                    let name: &[u8] = name.as_bstr().as_ref();
                    std::str::from_utf8(name)
                        .map_err(|_| Fallback::Unresolved)?
                        .to_string()
                }
            };
            reference = self.exact_reference(&target)?.ok_or(Fallback::Unresolved)?;
        }
        Err(Fallback::Unresolved)
    }
}
