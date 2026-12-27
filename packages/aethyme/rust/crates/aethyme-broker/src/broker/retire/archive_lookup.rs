//! Which recovery archive a retired checkout comes back from, for a restore
//! that falls back to the session branch when there is none: "none" has to
//! be proven, because the branch holds none of the archived changes.

use super::*;
use crate::cleanup_resolve::{CheckedArchiveRoot, MANIFEST_FILE};
use crate::store::repository_binding::RepositoryWorktreeBindingState;

mod archive_checks;
mod lookup;
mod lookup_types;
mod newest_lookup;
mod records;

use archive_checks::archive_present;
pub(super) use archive_checks::archive_proven_gone;
use archive_checks::named_for_session;
pub(crate) use lookup_types::ArchiveLookup;
pub(crate) use lookup_types::UnknownArchive;
pub(super) use records::RecordUnreadable;
pub(super) use records::UNREADABLE_RECORDS_KEY;
pub(super) use records::UnreadableRecord;
use records::entry_in;
use records::session_archives;
