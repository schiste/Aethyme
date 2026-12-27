//! Reading commits and trees.

use super::*;

impl InProcess {
    pub(super) fn object(&self, id: gix::ObjectId) -> Result<gix::Object<'_>, Fallback> {
        self.repo
            .try_find_object(id)
            .map_err(|_| Fallback::Gix)?
            .ok_or(Fallback::ObjectMissing)
    }

    pub(super) fn peel_to_commit(&self, mut id: gix::ObjectId) -> Result<gix::ObjectId, Fallback> {
        let mut expected = None;
        for _ in 0..MAX_TAG_DEPTH {
            let object = self.object(id)?;
            // Git refuses a tag whose `type` header names another kind.
            if expected.is_some_and(|kind| kind != object.kind) {
                return Err(Fallback::TagTypeMismatch);
            }
            match object.kind {
                gix::objs::Kind::Commit => return Ok(object.id),
                gix::objs::Kind::Tag => {
                    let tag = gix::objs::TagRef::from_bytes(&object.data, self.repo.object_hash())
                        .map_err(|_| Fallback::Gix)?;
                    expected = Some(tag.target_kind);
                    id = tag.target();
                }
                gix::objs::Kind::Tree | gix::objs::Kind::Blob => {
                    return Err(Fallback::NotACommit);
                }
            }
        }
        Err(Fallback::Unresolved)
    }

    /// The tree of the commit `revision` names.
    pub(super) fn tree_of(&self, revision: &str) -> Result<gix::ObjectId, Fallback> {
        let commit = self.object(self.commit_id(revision)?)?;
        gix::objs::CommitRefIter::from_bytes(&commit.data, self.repo.object_hash())
            .tree_id()
            .map_err(|_| Fallback::Gix)
    }

    /// The entry at `path` below `tree`, as Git's `<rev>:<path>` lookup and
    /// `ls-tree` find it; `None` when a component is absent.
    pub(super) fn tree_entry(
        &self,
        tree: gix::ObjectId,
        path: &str,
    ) -> Result<Option<(gix::objs::tree::EntryMode, gix::ObjectId)>, Fallback> {
        let components = path_components(path)?;
        let mut tree = tree;
        for (index, component) in components.iter().enumerate() {
            let object = self.object(tree)?;
            if object.kind != gix::objs::Kind::Tree {
                return Err(Fallback::MalformedTree);
            }
            let Some((mode, id)) =
                find_tree_entry(&object.data, self.repo.object_hash(), component.as_bytes())?
            else {
                return Ok(None);
            };
            if index + 1 == components.len() {
                return Ok(Some((mode, id)));
            }
            // Git reports nothing below a file or a submodule; that absence
            // is left to Git rather than proven here.
            if !mode.is_tree() {
                return Err(Fallback::PathThroughNonTree);
            }
            tree = id;
        }
        Err(Fallback::UnsupportedPath)
    }
}
