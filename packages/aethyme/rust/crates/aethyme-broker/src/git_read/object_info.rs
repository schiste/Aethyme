//! The kind and size of an object.

use super::*;

impl InProcess {
    /// The kind of a local object, without reading it.
    pub(super) fn object_kind(&self, id: gix::ObjectId) -> Result<gix::objs::Kind, Fallback> {
        Ok(self
            .repo
            .try_find_header(id)
            .map_err(|_| Fallback::Gix)?
            .ok_or(Fallback::ObjectMissing)?
            .kind())
    }

    /// Kind and size of a local blob, without reading it.
    pub(super) fn blob_size(&self, id: gix::ObjectId) -> Result<u64, Fallback> {
        let header = self
            .repo
            .try_find_header(id)
            .map_err(|_| Fallback::Gix)?
            .ok_or(Fallback::ObjectMissing)?;
        if header.kind() != gix::objs::Kind::Blob {
            return Err(Fallback::NotABlob);
        }
        Ok(header.size())
    }
}

/// An object finder for the ancestry walk that records a missing object, or
/// one that is not a commit, instead of letting the walk skip it silently.
pub(super) struct MissIsRecorded<'a> {
    pub(super) objects: &'a gix::OdbHandle,
    pub(super) missing: &'a std::cell::Cell<bool>,
}

impl gix::objs::Find for MissIsRecorded<'_> {
    fn try_find<'a>(
        &self,
        id: &gix::oid,
        buffer: &'a mut Vec<u8>,
    ) -> gix::error::Result<Option<gix::objs::Data<'a>>> {
        let found = gix::objs::Find::try_find(self.objects, id, buffer)?;
        if found
            .as_ref()
            .is_none_or(|data| data.kind != gix::objs::Kind::Commit)
        {
            self.missing.set(true);
        }
        Ok(found)
    }
}
