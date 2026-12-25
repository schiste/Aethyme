//! Read-only Git queries answered in-process by gitoxide (`gix`), with the
//! `git` program behind every answer gitoxide cannot prove equal.
//!
//! On the busiest repository, 0.8.162 started 323,258 Git processes in about
//! 13 hours, most of them one-line reads such as `rev-parse --verify` and
//! `merge-base --is-ancestor`. A process costs milliseconds on a loaded
//! machine; the same read in-process costs microseconds.
//!
//! Each query has two implementations of [`GitRead`]: [`InProcess`] here and
//! `ProgramRead` in `git.rs`, which keeps the exact command the broker ran
//! before. [`answer`] tries the in-process one and runs the program on any
//! [`Fallback`], so an in-process failure is never an answer. The rules that
//! keep the two equal:
//!
//! - Only a positive ref resolution is answered here. A name that resolves to
//!   nothing goes to Git, which also knows short object ids, reflog syntax
//!   and pseudo refs.
//! - A name is resolved by Git's own rule order (`<name>`, `refs/<name>`,
//!   `refs/tags/<name>`, `refs/heads/<name>`, `refs/remotes/<name>`,
//!   `refs/remotes/<name>/HEAD`), each candidate looked up exactly.
//! - `packed-refs` must be the same file before and after the lookup, so a
//!   concurrent `pack-refs` or ref deletion falls back instead of reading a
//!   ref as missing.
//! - A missing object is a fallback, never "absent" or "not contained": the
//!   build has no network features, so a partial clone is never fetched.
//!   The ancestry walk records every object it cannot find (gitoxide alone
//!   would skip it) and falls back, and never runs in a promisor repository.
//! - Grafts, replace refs, shallow history (for ancestry), SHA-256, non-file
//!   ref storage, unknown repository extensions, reduced trust, inherited
//!   `GIT_*` routing or history variables, an expired Git deadline, and (for
//!   the uninterruptible ancestry walk) any active Git deadline all fall back,
//!   preserving each call site's current semantics.
//! - Symbolic refs are followed for at most four hops (Git reads five refs),
//!   loose refs must have a form Git accepts, and a tag whose `type` header
//!   disagrees with its target falls back.
//! - A path in a tree is looked up component by component, byte for byte.
//!   Only a missing component is answered as absent; a component that exists
//!   but is not a tree, a final entry the caller cannot use as a file (a
//!   tree, a submodule, an unusual mode), and a tree Git could read
//!   differently (entries out of order, a repeated name, a name with a slash)
//!   fall back. A blob larger than the caller's limit falls back, so Git
//!   reports the limit as before. A path with any non-ASCII byte falls back:
//!   with `core.precomposeUnicode` (the macOS default) Git rewrites a
//!   decomposed argument to its composed form before the lookup, which a
//!   byte comparison would not match.
//!
//! `AETHYME_GIT_IN_PROCESS` set to anything but `1`, `true`, `on` or `yes`,
//! and `[git] in_process = false` in the main checkout's
//! `.aethyme/config.toml`, force the program everywhere. A repository whose
//! common directory is not `<main checkout>/.git` (bare, `--separate-git-dir`)
//! always uses the program, since the switch cannot be located.

use crate::git::GitError;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

mod change_time;
mod dispatch;
mod eligibility;
mod file_stamps;
mod labels;
mod names;
mod object_info;
mod objects;
mod references;
mod repository_open;
mod spec;
mod switches;
#[cfg(test)]
#[path = "git_read_tests.rs"]
mod tests;
mod tree_search;

use change_time::change_time;
#[cfg(test)]
use dispatch::in_process;
pub(crate) use dispatch::{answer, preconditions};
#[cfg(test)]
use eligibility::in_process_off;
#[cfg(test)]
use eligibility::in_process_only;
use eligibility::{configured_off, known_extensions_only, well_formed_loose_ref};
use file_stamps::FileStamp;
use object_info::MissIsRecorded;
use spec::{Spec, classify, path_components, symbolic_target_name};
use switches::{ancestry_walk_unbounded_ok, disabled_by_environment};
#[cfg(test)]
use tree_search::git_tree_order;
use tree_search::{candidates, find_tree_entry};

/// Environment kill switch: unset, `1`, `true`, `on` or `yes` allows
/// in-process reads; any other value forces the program.
pub(crate) const IN_PROCESS_ENV: &str = "AETHYME_GIT_IN_PROCESS";

/// Git reads at most five refs per resolution (`SYMREF_MAXDEPTH`), the named
/// one included, so a chain of more than four symbolic hops is dangling to
/// Git.
const MAX_SYMREF_HOPS: usize = 4;

/// Extensions whose presence does not change what these queries answer;
/// `objectFormat` and `refStorage` are checked for their values separately.
/// `relativeWorktrees` only changes how linked-worktree links are written,
/// which gitoxide follows; refs and objects read the same.
const KNOWN_EXTENSIONS: [&str; 7] = [
    "noop",
    "preciousobjects",
    "partialclone",
    "worktreeconfig",
    "relativeworktrees",
    "objectformat",
    "refstorage",
];

/// Tag chains longer than this go to Git rather than being followed here.
const MAX_TAG_DEPTH: usize = 32;

/// Names longer than this go to Git.
const MAX_NAME_BYTES: usize = 1024;

/// Paths longer than this go to Git.
const MAX_PATH_BYTES: usize = 4096;

/// Files read whole from a revision (`show <rev>:<path>`) larger than this go
/// to Git, which streams them.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The remote's default branch, as `origin_head_default` reads it.
const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";

/// One kind of read-only query, the key of its counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadKind {
    /// `rev-parse --verify --quiet <spec>^{commit}`
    ResolveCommit,
    /// `rev-parse HEAD`
    HeadCommit,
    /// `rev-parse <spec>^{tree}`
    CommitTree,
    /// `merge-base --is-ancestor <ancestor> <descendant>`
    IsAncestor,
    /// `symbolic-ref --quiet <name>`
    SymbolicRef,
    /// `for-each-ref refs/remotes/origin/HEAD`, with its checked slow path
    OriginHeadDefault,
    /// `ls-tree -z --full-tree <commit> -- :(literal)<path>...`
    ConfigTreeEntries,
    /// `cat-file blob <object>`
    BlobBytes,
    /// `cat-file -e <rev>:<path>`, then `show <rev>:<path>`
    FileAtRevision,
    /// `cat-file -e <rev>:<path>`
    PathExistsAt,
}

/// Why a query went to the `git` program instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fallback {
    /// The kill switch is set (environment or `[git] in_process`).
    Disabled,
    /// Inherited `GIT_*` routing or configuration, or isolated graph Git.
    Environment,
    /// The enclosing Git deadline has expired: Git reports the timeout.
    Deadline,
    /// gitoxide could not open the repository.
    Open,
    /// The repository is not fully trusted (ownership, `safe.directory`).
    Untrusted,
    /// Not a SHA-1 repository with files ref storage.
    Format,
    /// Grafts, replace refs, or shallow history for an ancestry query.
    HistoryOverride,
    /// Revision syntax this module does not parse.
    UnsupportedSpec,
    /// No candidate ref exists: Git decides (short ids, absence).
    NotFound,
    /// A file in the Git directory shares the name, which Git may read.
    RootFileShadow,
    /// A dangling or too deep symbolic ref.
    Unresolved,
    /// An object is not in the local object database.
    ObjectMissing,
    /// The object does not peel to a commit.
    NotACommit,
    /// `packed-refs` changed during the lookup.
    ConcurrentRefUpdate,
    /// Any other gitoxide error.
    Gix,
    /// gitoxide panicked.
    Panic,
    /// A loose ref file Git would treat as broken.
    BrokenRef,
    /// A tag whose `type` header disagrees with the object it names.
    TagTypeMismatch,
    /// A path with empty, `.` or `..` components, or other syntax this module
    /// does not look up.
    UnsupportedPath,
    /// A path with a non-ASCII byte: Git may rewrite it to another Unicode
    /// normalization (`core.precomposeUnicode`) before looking it up.
    NonAsciiPath,
    /// A leading path component exists but is not a tree.
    PathThroughNonTree,
    /// The entry is a tree, a submodule, or has a mode the caller does not
    /// read as a regular file.
    NotARegularFile,
    /// A tree whose entries are out of Git's order, repeat a name, or carry a
    /// name Git's lookup could match differently.
    MalformedTree,
    /// The object is not a blob.
    NotABlob,
    /// The blob is larger than the caller reads.
    TooLarge,
    /// A symbolic ref whose target is outside what the caller accepts, or a
    /// ref that is not symbolic where the caller needs one.
    UnexpectedTarget,
}

/// The read-only queries with an in-process implementation. `ProgramRead`
/// (in `git.rs`) runs the exact Git command named on each method.
pub(crate) trait GitRead {
    type Error;
    /// `git rev-parse --verify --quiet <spec>^{commit}`.
    fn resolve_commit(&self, spec: &str) -> Result<String, Self::Error>;
    /// `git rev-parse HEAD`.
    fn head_commit(&self) -> Result<String, Self::Error>;
    /// `git rev-parse <spec>^{tree}`.
    fn commit_tree(&self, spec: &str) -> Result<String, Self::Error>;
    /// `git merge-base --is-ancestor <ancestor> <descendant>`.
    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, Self::Error>;
    /// `git symbolic-ref --quiet <name>`: the ref a symbolic chain ends at,
    /// `None` when `name` is not symbolic.
    fn symbolic_ref(&self, name: &str) -> Result<Option<String>, Self::Error>;
    /// `git for-each-ref --count=1 refs/remotes/origin/HEAD` and its checked
    /// slow path: `(origin/<branch>, commit)`, `None` when absent.
    fn origin_head_default(&self) -> Result<Option<(String, String)>, Self::Error>;
    /// `git ls-tree -z --full-tree <commit> -- :(literal)<path>...`: the blob
    /// of each regular file among `paths`, keyed by path.
    fn config_tree_entries(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, Self::Error>;
    /// `git cat-file blob <object>`: a blob of more than `limit` bytes is
    /// Git's to refuse.
    fn blob_bytes(&self, object: &str, limit: usize) -> Result<Vec<u8>, Self::Error>;
    /// `git cat-file -e <rev>:<path>`, then `git show <rev>:<path>` as lossy
    /// UTF-8 without trailing whitespace; `None` when the first fails.
    fn file_at_revision(&self, revision: &str, path: &str) -> Result<Option<String>, Self::Error>;
    /// `git cat-file -e <rev>:<path>`.
    fn path_exists_at(&self, revision: &str, path: &str) -> Result<bool, Self::Error>;
}

/// A repository opened by gitoxide for one query, after every
/// repository-wide reason to fall back has been ruled out.
pub(crate) struct InProcess {
    repo: gix::Repository,
}

impl GitRead for InProcess {
    type Error = Fallback;

    fn resolve_commit(&self, spec: &str) -> Result<String, Fallback> {
        Ok(self.commit_id(spec)?.to_string())
    }

    fn head_commit(&self) -> Result<String, Fallback> {
        // `rev-parse HEAD` prints HEAD's target unpeeled; only a commit
        // target is answered here, so peeling is the identity.
        let id = self.resolve_name("HEAD")?;
        let object = self.object(id)?;
        if object.kind != gix::objs::Kind::Commit {
            return Err(Fallback::NotACommit);
        }
        Ok(id.to_string())
    }

    fn commit_tree(&self, spec: &str) -> Result<String, Fallback> {
        let tree = self.tree_of(spec)?;
        // Git parses the tree it peels to; a missing one is Git's to report.
        if !self.repo.has_object(tree) {
            return Err(Fallback::ObjectMissing);
        }
        Ok(tree.to_string())
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, Fallback> {
        let ancestor = self.commit_id(ancestor)?;
        let descendant = self.commit_id(descendant)?;
        if ancestor == descendant {
            return Ok(true);
        }
        // A promisor repository may lack commits Git would fetch.
        if self
            .repo
            .config_snapshot()
            .string("extensions.partialClone")
            .is_some()
        {
            return Err(Fallback::ObjectMissing);
        }
        // gitoxide's walk skips a parent it cannot find, which would truncate
        // it into a wrong "no"; the finder records every miss instead, and
        // any miss leaves the answer to Git.
        let missing = std::cell::Cell::new(false);
        let finder = MissIsRecorded {
            objects: &self.repo.objects,
            missing: &missing,
        };
        let cache = self
            .repo
            .commit_graph_if_enabled()
            .map_err(|_| Fallback::Gix)?;
        let mut graph: gix::revwalk::Graph<
            '_,
            '_,
            gix::revwalk::graph::Commit<gix::revision::plumbing::merge_base::Flags>,
        > = gix::revwalk::Graph::new(finder, cache.as_ref());
        // An ancestor of `descendant` is their only best merge base.
        let bases = gix::revision::plumbing::merge_base(ancestor, &[descendant], &mut graph)
            .map_err(|_| Fallback::Gix)?;
        if missing.get() {
            return Err(Fallback::ObjectMissing);
        }
        Ok(bases.is_some_and(|bases| bases.iter().any(|base| *base == ancestor)))
    }

    fn symbolic_ref(&self, name: &str) -> Result<Option<String>, Fallback> {
        // Git prints the ref the chain ends at, which it reads whether or not
        // it exists; a dangling end is left to Git, like any absence.
        if name != "HEAD" && !name.starts_with("refs/") {
            return Err(Fallback::UnsupportedSpec);
        }
        if classify(name)? != Spec::Name(name) {
            return Err(Fallback::UnsupportedSpec);
        }
        let mut reference = self.exact_reference(name)?.ok_or(Fallback::NotFound)?;
        let mut end = None;
        for hop in 0..=MAX_SYMREF_HOPS {
            let target = match reference.target() {
                gix::refs::TargetRef::Object(_) => return Ok(end),
                gix::refs::TargetRef::Symbolic(_) if hop == MAX_SYMREF_HOPS => break,
                gix::refs::TargetRef::Symbolic(target) => {
                    symbolic_target_name(target.as_bstr().as_ref())?
                }
            };
            reference = self.exact_reference(&target)?.ok_or(Fallback::Unresolved)?;
            end = Some(target);
        }
        Err(Fallback::Unresolved)
    }

    fn origin_head_default(&self) -> Result<Option<(String, String)>, Fallback> {
        // Only the listing's fast-path answer is given here: one symbolic hop
        // into `refs/remotes/origin/`, ending at a local commit. Absence, a
        // direct ref, a longer chain and a tag are the checked path's.
        let reference = self
            .exact_reference(ORIGIN_HEAD)?
            .ok_or(Fallback::NotFound)?;
        let target = match reference.target() {
            gix::refs::TargetRef::Symbolic(target) => {
                symbolic_target_name(target.as_bstr().as_ref())?
            }
            gix::refs::TargetRef::Object(_) => return Err(Fallback::UnexpectedTarget),
        };
        let short = target
            .strip_prefix("refs/remotes/")
            .filter(|short| short.starts_with("origin/"))
            .ok_or(Fallback::UnexpectedTarget)?
            .to_string();
        let resolved = self.exact_reference(&target)?.ok_or(Fallback::Unresolved)?;
        let id = match resolved.target() {
            gix::refs::TargetRef::Object(id) => id.to_owned(),
            gix::refs::TargetRef::Symbolic(_) => return Err(Fallback::Unresolved),
        };
        if self.object_kind(id)? != gix::objs::Kind::Commit {
            return Err(Fallback::NotACommit);
        }
        Ok(Some((short, id.to_string())))
    }

    fn config_tree_entries(
        &self,
        commit: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, Fallback> {
        let tree = self.tree_of(commit)?;
        let mut entries = BTreeMap::new();
        for path in paths {
            let Some((mode, id)) = self.tree_entry(tree, path)? else {
                continue;
            };
            // Git prints canonical modes; only the two it would print
            // unchanged are answered, anything else is the caller's error
            // to report from Git's listing.
            if !matches!(mode.value(), 0o100644 | 0o100755) {
                return Err(Fallback::NotARegularFile);
            }
            entries.insert(path.clone(), id.to_string());
        }
        Ok(entries)
    }

    fn blob_bytes(&self, object: &str, limit: usize) -> Result<Vec<u8>, Fallback> {
        // Git peels a tag to the blob it names; only a blob id is read here.
        let Spec::Id(id) = classify(object)? else {
            return Err(Fallback::UnsupportedSpec);
        };
        if self.blob_size(id)? > limit as u64 {
            return Err(Fallback::TooLarge);
        }
        Ok(self.object(id)?.detach().data)
    }

    fn file_at_revision(&self, revision: &str, path: &str) -> Result<Option<String>, Fallback> {
        let tree = self.tree_of(revision)?;
        let Some((mode, id)) = self.tree_entry(tree, path)? else {
            return Ok(None);
        };
        // `show` prints a tree as a listing and a submodule's commit only
        // when it happens to be local; both are Git's.
        if !mode.is_blob_or_symlink() {
            return Err(Fallback::NotARegularFile);
        }
        if self.blob_size(id)? > MAX_FILE_BYTES {
            return Err(Fallback::TooLarge);
        }
        let blob = self.object(id)?;
        Ok(Some(
            String::from_utf8_lossy(&blob.data).trim_end().to_string(),
        ))
    }

    fn path_exists_at(&self, revision: &str, path: &str) -> Result<bool, Fallback> {
        let tree = self.tree_of(revision)?;
        let Some((mode, id)) = self.tree_entry(tree, path)? else {
            return Ok(false);
        };
        // A submodule names a commit in another repository, which a promisor
        // repository may try to fetch: Git's to answer.
        if mode.is_commit() {
            return Err(Fallback::NotARegularFile);
        }
        if !self.repo.has_object(id) {
            return Err(Fallback::ObjectMissing);
        }
        Ok(true)
    }
}
