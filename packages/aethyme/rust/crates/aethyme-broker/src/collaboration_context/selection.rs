//! Selecting which contributions to show.

use super::*;

/// A brief attached to a candidate, as selection sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateBrief {
    pub tokens: usize,
    pub scope_refs: Vec<String>,
}

/// A retained contribution that may match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    /// Capture order: larger is more recent.
    pub seq: i64,
    pub changed: Vec<Vec<u8>>,
    pub brief: Option<CandidateBrief>,
    pub visible: bool,
}

/// What selection is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionQuery {
    pub scope: Vec<Vec<u8>>,
    /// The reader named its exact source.
    pub has_source: bool,
    pub analysis: Vec<AnalysisSummary>,
    pub budget: Budget,
    /// Contributions that should have been considered but could not be read.
    pub unreadable: Vec<String>,
    /// Related paths beyond [`MAX_RELATED_PATHS`] were not considered.
    pub related_truncated: bool,
    /// Candidates beyond [`MAX_CANDIDATES`] were not read.
    pub candidates_truncated: bool,
}

/// One matched reason. `values` are paths, scope refs, or `(path, edge)`
/// pairs, sorted and capped; `total` is the count before the cap, counting
/// distinct paths for impact edges as ranking does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub kind: ReasonKind,
    pub values: Vec<ReasonValue>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReasonValue {
    Path(Vec<u8>),
    ScopeRef(String),
    Edge(Vec<u8>, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// Index into the candidates given to [`select`].
    pub candidate: usize,
    pub rank: usize,
    pub reasons: Vec<Reason>,
    /// `None` without a brief; `Some(false)` when it did not fit the budget.
    pub brief_included: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextFreshness {
    Exact,
    Stale,
    /// No reader source: nothing can be exact.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub items: Vec<Selected>,
    /// Visible contributions that matched, returned or not.
    pub matched: usize,
    pub brief_tokens: usize,
    pub truncated_by: BTreeSet<&'static str>,
    pub gaps: BTreeSet<String>,
    pub freshness: ContextFreshness,
}

impl Selection {
    pub fn coverage(&self) -> &'static str {
        if self.gaps.is_empty() {
            "complete_within_profile"
        } else {
            "partial"
        }
    }

    /// `None` reads as unknown and is omitted from the record.
    pub fn freshness(&self) -> Option<&'static str> {
        match self.freshness {
            ContextFreshness::Exact => Some("exact"),
            ContextFreshness::Stale => Some("stale"),
            ContextFreshness::Unknown => None,
        }
    }

    pub fn limits(&self) -> &'static str {
        if self.truncated_by.is_empty() {
            "within_limits"
        } else {
            "truncated"
        }
    }

    /// Whether an empty result means "nothing relevant": only when nothing
    /// is missing, stale, unknown or cut.
    pub fn absence_is_evidence(&self) -> bool {
        self.gaps.is_empty()
            && self.freshness == ContextFreshness::Exact
            && self.truncated_by.is_empty()
    }
}
