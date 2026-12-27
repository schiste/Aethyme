//! What a remote answered, with its advisories.

use super::*;

pub(in super::super) const PUSH_EVIDENCE_REMOTE: &str = "aethyme-push-evidence";

/// Exact remote refs read for a push, and one advisory ref read alongside
/// them. See [`GitRepo::remote_ref_oids_with_advisory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteRefObservation {
    pub(crate) refs: BTreeMap<String, Option<String>>,
    pub(crate) advisory: Option<Option<String>>,
}

pub(in super::super) enum AdvisoryLine {
    /// The advisory ref itself.
    Exact,
    /// A longer ref only the advisory pattern matched by path tail.
    TailOnly,
    /// Not the advisory pattern's line: the destinations' rules apply.
    NotAdvisory,
}

/// Whether an unrequested `ls-remote` line came from the advisory pattern.
///
/// Git prints every ref whose path ends in `/<pattern>`. A line that a
/// destination pattern could also have produced keeps failing the read as it
/// always did, so the advisory pattern never changes the destinations' outcome.
pub(in super::super) fn advisory_line(
    advisory: Option<&str>,
    destinations: &[String],
    line_ref: &str,
) -> AdvisoryLine {
    let Some(advisory) = advisory else {
        return AdvisoryLine::NotAdvisory;
    };
    let tail_of = |pattern: &str| line_ref.ends_with(&format!("/{pattern}"));
    if destinations
        .iter()
        .any(|destination| tail_of(destination.as_str()))
    {
        return AdvisoryLine::NotAdvisory;
    }
    if line_ref == advisory {
        AdvisoryLine::Exact
    } else if tail_of(advisory) {
        AdvisoryLine::TailOnly
    } else {
        AdvisoryLine::NotAdvisory
    }
}
