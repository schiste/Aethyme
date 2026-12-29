//! Overlap between a session's change and the repository's open pull requests.
//!
//! Lease overlap compares live sessions. Since `broker push` (#433) every
//! session publishes its branch and opens a pull request, so in-flight work
//! outlives the session that wrote it: an agent can finish, and its PR can sit
//! in review while a new session edits the same lines. Nothing compared a
//! session with those PRs.
//!
//! Merge conflicts are rare -- measured 2026-09-30, 1-2% of sessions in most
//! repositories, 20% in one -- so this must be a precise warning, never a
//! gate. It compares changed *line ranges*, not paths: two changes conflict in
//! Git only when their hunks overlap or nearly touch, and "same file" alone is
//! reported at the lowest severity.
//!
//! Cost is split by command. `broker push` is an explicit, network-using
//! command: it lists open PRs through `gh`, reads each PR's diff from the local
//! remote-tracking ref when that ref is current and from `gh pr diff` only when
//! it is not, and caches the result in broker `meta`. `status` and `start`
//! read only that cache and local refs; they never touch the network.

use crate::session_push::{TrackedDefault, tracked_default};
use crate::{
    Broker, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait, StatusAdvice,
    StatusAdviceSeverity,
};
use std::collections::BTreeMap;
use std::path::Path;

mod advice;
mod cache;
mod diff;
mod listing;
mod planned_paths;
mod provider_ranges;
mod push;
mod reads;
mod recorded;
mod shared_ranges;
mod spans;
mod wording;

#[cfg(test)]
use advice::all_pr_owners_inactive;
use diff::checked_key;
use diff::parse_open_prs;
pub(crate) use diff::parse_unified_diff;
use diff::ranges_key;
use listing::listed_session_pr;
use listing::other_open_prs;
#[cfg(test)]
use reads::complete_github_read_output;
use spans::compare;
#[cfg(test)]
pub(crate) use spans::spans_conflict;
use spans::wait;
use wording::heads_up;
use wording::overlap_advice;

/// Open PRs one `gh pr list` asks for. A repository with more open PRs than
/// this is checked against the most recent ones; the report says so.
pub(crate) const MAX_OPEN_PRS: usize = 30;

/// PR diffs one push may fetch through `gh pr diff` when the PR's head commit
/// is not on this machine. The rest are reported as unknown rather than slowing the push.
const MAX_GH_DIFFS_PER_PUSH: usize = 8;

/// A diff larger than this is summarized as "unknown" rather than parsed.
const MAX_DIFF_BYTES: usize = 4 << 20;

/// A diff touching more files than this is too broad to say anything precise.
const MAX_FILES_PER_DIFF: usize = 2_000;

/// Detailed line coordinates stay small even when a PR touches many paths.
const MAX_REPORTED_RANGE_FILES: usize = 5;

const MAX_REPORTED_RANGES_PER_SIDE: usize = 8;

/// A push reuses a PR listing younger than this instead of asking `gh` again.
const LIST_REUSE_MS: i64 = 10 * 60_000;

/// `status` ignores a listing older than this: the PRs it names may have
/// merged or moved, and a stale warning is worse than none.
const LIST_STALE_MS: i64 = 24 * 3_600_000;

/// Lines of separation below which two changes are reported as conflicting.
/// Git conflicts on overlapping or directly adjoining hunks; three lines is
/// the default diff context, so changes closer than that also read as one
/// edit to a reviewer.
const ADJACENT_LINES: u32 = 3;

/// A whole-file change (created, deleted, binary, renamed) as a line range.
const WHOLE_FILE: (u32, u32) = (0, u32::MAX);

const OPEN_PRS_KEY: &str = "pr_overlap.open_prs";

const INVALIDATED_OPEN_PRS: &str = r#"{"fetched_at_ms":0,"base":"","prs":[]}"#;

/// Changed old-side line ranges per path, inclusive, sorted and merged.
pub(crate) type FileRanges = BTreeMap<String, Vec<(u32, u32)>>;

/// One open PR this session's change touches.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrOverlap {
    pub pr: i64,
    pub url: String,
    /// Paths both changes touch.
    pub files: Vec<String>,
    /// True when, in at least one of those paths, the changed lines overlap or
    /// lie within three lines of each other -- the shape Git conflicts on.
    pub conflicting_hunks: bool,
    /// Bounded old-side conflict spans for the paths above. Older recorded
    /// checks omit this field; when present, `truncated` says some detail was
    /// omitted and the path/conflict fields remain the complete comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_ranges: Option<PrOverlapLineDetails>,
}

/// Bounded changed-line detail for one PR overlap.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrOverlapLineDetails {
    pub files: Vec<PrOverlapPathRanges>,
    pub truncated: bool,
    /// The PR-side diff is either verified against the captured local default
    /// or supplied by GitHub when no matching local head ref is available.
    pub pull_request_basis: PrOverlapRangeBasis,
}

/// The two changes' inclusive old-side conflict spans for one shared path.
/// The session uses its diff against the captured default's merge base. The
/// PR basis is recorded separately because it can come from the provider when
/// no matching local head ref is available. Insertion-only spans can include
/// the neighboring line boundary.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrOverlapPathRanges {
    pub path: String,
    pub session_old_side: Vec<PrOverlapLineRange>,
    pub pull_request_old_side: Vec<PrOverlapLineRange>,
}

/// Provenance of the PR-side ranges shown in an overlap report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrOverlapRangeBasis {
    TrackedDefaultMergeBase,
    ProviderDiff,
}

/// A concrete inclusive old-side span or a parser-classified whole-file change.
/// A span may start at line zero for an insertion before the first old line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrOverlapLineRange {
    Lines { start: u32, end: u32 },
    WholeFile,
}

/// The result of comparing one session with the open PRs.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PrOverlapCheck {
    pub overlaps: Vec<PrOverlap>,
    /// Open PRs whose change could not be read (no current local ref and no
    /// `gh` diff within budget, or a diff too large to parse).
    pub unknown_prs: Vec<i64>,
    /// When the PR listing used was taken, Unix epoch milliseconds.
    pub listed_at_ms: Option<i64>,
    /// True when a complete open-PR listing could not be read for this check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listing_unavailable: bool,
}

/// Cached changed paths that intersect a session's explicit planned leases.
/// This is intentionally path-only; it does not estimate line conflicts.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PlannedPathPrOverlap {
    pub(crate) pr: i64,
    pub(crate) url: String,
    /// Changed PR paths that equal or fall under an explicit planned path.
    pub(crate) files: Vec<String>,
}

/// Availability and path-only overlap results for explicit `start --path`
/// declarations. Missing or stale data is represented as a warning rather
/// than an empty result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PlannedPathPrOverlapCheck {
    /// Whether the cached PR listing is fresh and matches the local default.
    pub(crate) cache_available: bool,
    pub(crate) overlaps: Vec<PlannedPathPrOverlap>,
    /// PRs in a usable listing whose current changed paths could not be read.
    pub(crate) unknown_prs: Vec<i64>,
    pub(crate) listed_at_ms: Option<i64>,
    /// The listing is capped at this many PRs when it is refreshed by push.
    pub(crate) checked_open_pr_limit: usize,
    /// True when the cached listing reached its cap and more PRs may exist.
    pub(crate) listing_may_be_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct OpenPr {
    number: i64,
    url: String,
    head: String,
    head_oid: Option<String>,
    /// `isDraft` as GitHub reported it; absent in listings cached before it
    /// was requested, which therefore never stand in for a PR lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft: Option<bool>,
    /// `isCrossRepository` as GitHub reported it; absent when it did not say,
    /// or in listings cached before it was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cross_repository: Option<bool>,
}

/// The session's own open pull request, read from an open-PR listing that
/// this push fetched itself (see [`listed_session_pr`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedSessionPr {
    pub(crate) number: i64,
    pub(crate) url: String,
    pub(crate) draft: bool,
    /// When the listing it came from was fetched, Unix epoch milliseconds.
    pub(crate) listed_at_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OpenPrListing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    fetched_at_ms: i64,
    base: String,
    prs: Vec<OpenPr>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct CachedRanges {
    head_oid: String,
    #[serde(default)]
    base_oid: Option<String>,
    ranges: FileRanges,
}

/// A reporting-only push result. Binding every input lets routine status
/// read it without recomputing ranges, and never present an obsolete warning.
#[derive(serde::Serialize, serde::Deserialize)]
struct RecordedPrOverlap {
    head: String,
    baseline: String,
    baseline_ref: String,
    listing: String,
    check: PrOverlapCheck,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_owner_advice_requires_complete_known_inactive_ownership() {
        use crate::{SessionCleanupState as Cleanup, SessionStatus as Status};
        let closed = (1, Some(Cleanup::Closed));
        let open = (2, Some(Cleanup::Open));
        let mut derived = BTreeMap::new();
        assert!(!all_pr_owners_inactive(&[], &derived));
        assert!(all_pr_owners_inactive(
            &[closed, (3, Some(Cleanup::Cleaned))],
            &derived
        ));
        assert!(!all_pr_owners_inactive(&[closed, (3, None)], &derived));
        assert!(!all_pr_owners_inactive(&[closed, open], &derived));
        for status in [
            Status::Active,
            Status::Idle,
            Status::Closed,
            Status::Cleaned,
        ] {
            derived.insert(2, status);
            assert!(!all_pr_owners_inactive(&[closed, open], &derived));
        }
        for status in [Status::Stale, Status::Exited] {
            derived.insert(2, status);
            assert!(all_pr_owners_inactive(&[closed, open], &derived));
        }
        assert!(all_pr_owners_inactive(&vec![closed; 100], &derived));
        assert!(!all_pr_owners_inactive(&vec![closed; 101], &derived));
        let legacy: OpenPrListing = serde_json::from_str(INVALIDATED_OPEN_PRS).unwrap();
        assert!(legacy.repository.is_none());
    }

    #[test]
    fn a_truncated_github_read_is_not_passed_to_listing_or_diff_parsers() {
        let valid_prefix = "[{\"number\":12}]".to_string();
        assert_eq!(
            complete_github_read_output(valid_prefix.clone(), true),
            None,
            "even a valid JSON prefix is incomplete evidence"
        );
        assert_eq!(
            complete_github_read_output(valid_prefix.clone(), false),
            Some(valid_prefix)
        );
    }

    #[test]
    fn listing_unavailable_is_backward_compatible_and_explicit_when_set() {
        let previous = r#"{"overlaps":[],"unknown_prs":[],"listed_at_ms":null}"#;
        let restored: PrOverlapCheck = serde_json::from_str(previous).unwrap();
        assert!(!restored.listing_unavailable);
        assert!(
            serde_json::to_value(&restored)
                .unwrap()
                .get("listing_unavailable")
                .is_none()
        );

        let unavailable = PrOverlapCheck {
            listing_unavailable: true,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(unavailable).unwrap()["listing_unavailable"],
            true
        );
    }

    #[test]
    fn old_pr_overlap_records_omit_optional_line_details() {
        let previous = r#"{"pr":4,"url":"u","files":["f"],"conflicting_hunks":false}"#;
        let restored: PrOverlap = serde_json::from_str(previous).unwrap();
        assert_eq!(restored.line_ranges, None);
        assert!(
            serde_json::to_value(restored)
                .unwrap()
                .get("line_ranges")
                .is_none()
        );
    }

    const DIFF: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 1111111..2222222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,0 +11,2 @@ fn f() {
+one
+two
@@ -40,2 +42 @@ fn g() {
-x
-y
+z
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
index 4444444..0000000
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/image.png b/image.png
index 5555555..6666666 100644
Binary files a/image.png and b/image.png differ
";

    #[test]
    fn a_unified_diff_becomes_old_side_line_ranges() {
        let ranges = parse_unified_diff(DIFF).unwrap();
        assert_eq!(ranges["src/a.rs"], vec![(10, 11), (40, 41)]);
        assert_eq!(ranges["new.txt"], vec![WHOLE_FILE]);
        assert_eq!(ranges["gone.txt"], vec![WHOLE_FILE]);
        assert_eq!(ranges["image.png"], vec![WHOLE_FILE]);
    }

    #[test]
    fn context_lines_do_not_count_as_changes() {
        let diff = "\
diff --git a/f b/f
--- a/f
+++ b/f
@@ -5,7 +5,7 @@
 a
 b
 c
-d
+D
 e
 f
 g
";
        assert_eq!(parse_unified_diff(diff).unwrap()["f"], vec![(8, 8)]);
    }

    #[test]
    fn nearby_hunks_conflict_and_distant_ones_do_not() {
        assert!(spans_conflict(&[(10, 12)], &[(12, 14)]));
        assert!(spans_conflict(&[(10, 12)], &[(15, 16)]));
        assert!(!spans_conflict(&[(10, 12)], &[(16, 20)]));
        assert!(spans_conflict(&[WHOLE_FILE], &[(500, 501)]));
    }

    #[test]
    fn overlap_line_details_are_explicit_and_bounded() {
        let mut session = FileRanges::new();
        let mut pull_request = FileRanges::new();
        let range_count = MAX_REPORTED_RANGES_PER_SIDE as u32 + 1;
        for index in 0..MAX_REPORTED_RANGE_FILES + 1 {
            let path = format!("file-{index}.rs");
            session.insert(
                path.clone(),
                (1..=range_count)
                    .map(|line| (line * 10, line * 10))
                    .collect(),
            );
            pull_request.insert(path, vec![WHOLE_FILE]);
        }

        let (files, _, details) =
            compare(&session, &pull_request, PrOverlapRangeBasis::ProviderDiff).unwrap();
        assert_eq!(files.len(), MAX_REPORTED_RANGE_FILES + 1);
        assert_eq!(details.files.len(), MAX_REPORTED_RANGE_FILES);
        assert!(details.truncated);
        assert_eq!(
            details.files[0].session_old_side.len(),
            MAX_REPORTED_RANGES_PER_SIDE
        );
        assert_eq!(
            details.files[0].pull_request_old_side,
            vec![PrOverlapLineRange::WholeFile]
        );
        assert_eq!(
            details.files[0].session_old_side[0],
            PrOverlapLineRange::Lines { start: 10, end: 10 }
        );
        let encoded = serde_json::to_value(details).unwrap();
        assert_eq!(encoded["truncated"], true);
        assert_eq!(
            encoded["files"][0]["pull_request_old_side"][0]["kind"],
            "whole_file"
        );
        assert_eq!(encoded["pull_request_basis"], "provider_diff");
    }

    #[test]
    fn a_listing_keeps_open_prs_only() {
        let listing = r#"[
            {"number":1,"url":"u1","state":"OPEN","headRefName":"agent/a","headRefOid":"aaa"},
            {"number":2,"url":"u2","state":"MERGED","headRefName":"agent/b","headRefOid":"bbb"},
            {"number":3,"url":"u3","state":"CLOSED","headRefName":"agent/c"}
        ]"#;
        let prs = parse_open_prs(listing);
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 1);
        assert_eq!(prs[0].head_oid.as_deref(), Some("aaa"));
        assert!(parse_open_prs("not json").is_empty());
    }

    #[test]
    fn only_a_listing_this_push_fetched_stands_in_for_the_session_pr_lookup() {
        let listing = |prs: &str| OpenPrListing {
            repository: Some("o/r".into()),
            fetched_at_ms: 42_000,
            base: "main".into(),
            prs: parse_open_prs(prs),
        };
        let mine = listing(
            r#"[
            {"number":3,"url":"u3","state":"OPEN","headRefName":"agent/other","isDraft":false},
            {"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isDraft":true,"isCrossRepository":false}
        ]"#,
        );
        assert_eq!(
            listed_session_pr(&mine, "agent/mine", true),
            Some(ListedSessionPr {
                number: 7,
                url: "u7".into(),
                draft: true,
                listed_at_ms: 42_000,
            })
        );
        assert_eq!(
            listed_session_pr(&mine, "agent/mine", false),
            None,
            "a cached listing may predate the PR closing or leaving draft"
        );
        assert_eq!(
            listed_session_pr(&mine, "agent/absent", true),
            None,
            "absence is not evidence: the PR may target another base"
        );
        let no_draft_flag = listing(
            r#"[{"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isCrossRepository":false}]"#,
        );
        assert_eq!(
            listed_session_pr(&no_draft_flag, "agent/mine", true),
            None,
            "without isDraft the review decision cannot be made from the listing"
        );
        let twice = listing(
            r#"[
            {"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isDraft":false,"isCrossRepository":false},
            {"number":8,"url":"u8","state":"OPEN","headRefName":"agent/mine","isDraft":false,"isCrossRepository":false}
        ]"#,
        );
        assert_eq!(listed_session_pr(&twice, "agent/mine", true), None);
        let old_cache: OpenPrListing = serde_json::from_str(
            r#"{"fetched_at_ms":1,"base":"main","prs":[{"number":7,"url":"u7","head":"agent/mine","head_oid":null}]}"#,
        )
        .unwrap();
        assert_eq!(old_cache.prs[0].draft, None);
    }

    #[test]
    fn a_fork_listed_first_never_stands_in_for_the_session_pr() {
        let listing = |prs: &str| OpenPrListing {
            repository: Some("o/r".into()),
            fetched_at_ms: 42_000,
            base: "main".into(),
            prs: parse_open_prs(prs),
        };
        let fork = r#"{"number":5,"url":"u5","state":"OPEN","headRefName":"agent/mine","isDraft":false,"isCrossRepository":true}"#;
        let ours = r#"{"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isDraft":false,"isCrossRepository":false}"#;
        let silent =
            r#"{"number":6,"url":"u6","state":"OPEN","headRefName":"agent/mine","isDraft":false}"#;
        let found = |prs: String| {
            listed_session_pr(&listing(&prs), "agent/mine", true).map(|listed| listed.number)
        };
        assert_eq!(found(format!("[{fork}]")), None);
        assert_eq!(found(format!("[{fork},{ours}]")), Some(7));
        assert_eq!(found(format!("[{silent}]")), None);
    }

    #[test]
    fn severity_follows_the_strongest_overlap() {
        let disjoint = PrOverlapCheck {
            overlaps: vec![PrOverlap {
                pr: 4,
                url: "u".into(),
                files: vec!["f".into()],
                conflicting_hunks: false,
                line_ranges: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            overlap_advice(1, &disjoint).unwrap().severity,
            StatusAdviceSeverity::Info
        );
        let mut conflicting = disjoint.clone();
        conflicting.overlaps[0].conflicting_hunks = true;
        let row = overlap_advice(1, &conflicting).unwrap();
        assert_eq!(row.severity, StatusAdviceSeverity::Warning);
        assert!(
            row.commands[0].contains("rebase after #4"),
            "{:?}",
            row.commands
        );
        assert!(overlap_advice(1, &PrOverlapCheck::default()).is_none());
    }
}
