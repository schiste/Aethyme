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

use std::collections::BTreeMap;
use std::path::Path;

use crate::session_push::{TrackedDefault, tracked_default};
use crate::{
    Broker, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait, StatusAdvice,
    StatusAdviceSeverity,
};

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

fn ranges_key(number: i64) -> String {
    format!("pr_overlap.ranges.{number}")
}

fn complete_github_read_output(stdout: String, stdout_truncated: bool) -> Option<String> {
    (!stdout_truncated).then_some(stdout)
}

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

/// The session's open pull request from `listing`, so `push` can skip its
/// separate `gh pr list --head` lookup.
///
/// Only a listing fetched by this same push qualifies: a cached one may
/// predate the PR closing or leaving draft, and the draft flag decides whether
/// a review runs. Only positive evidence counts -- an absent PR may still be
/// open against another base or beyond the listing's cap, so absence falls
/// back to the lookup -- and only with a reported draft flag.
fn listed_session_pr(
    listing: &OpenPrListing,
    branch: &str,
    fetched_by_this_push: bool,
) -> Option<ListedSessionPr> {
    if !fetched_by_this_push {
        return None;
    }
    let mut matches = listing.prs.iter().filter(|pr| pr.head == branch);
    let pr = matches.next()?;
    if matches.next().is_some() || pr.url.is_empty() {
        return None;
    }
    Some(ListedSessionPr {
        number: pr.number,
        url: pr.url.clone(),
        draft: pr.draft?,
        listed_at_ms: listing.fetched_at_ms,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OpenPrListing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    fetched_at_ms: i64,
    base: String,
    prs: Vec<OpenPr>,
}

fn other_open_prs<'a>(
    listing: &'a OpenPrListing,
    session_branch: &'a str,
) -> impl Iterator<Item = &'a OpenPr> + 'a {
    listing
        .prs
        .iter()
        .filter(move |pr| pr.head != session_branch)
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

fn checked_key(session: i64) -> String {
    format!("pr_overlap.checked.{session}")
}

/// Parse `gh pr list --json number,url,state,headRefName,headRefOid,isDraft`.
/// Anything that is not an open PR is dropped; unparseable output is empty.
fn parse_open_prs(stdout: &str) -> Vec<OpenPr> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return Vec::new();
    };
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pr| {
            pr["state"]
                .as_str()
                .is_none_or(|state| state.eq_ignore_ascii_case("open"))
        })
        .filter_map(|pr| {
            Some(OpenPr {
                number: pr["number"].as_i64()?,
                url: pr["url"].as_str().unwrap_or_default().to_string(),
                head: pr["headRefName"].as_str()?.to_string(),
                head_oid: pr["headRefOid"]
                    .as_str()
                    .filter(|oid| !oid.is_empty())
                    .map(str::to_string),
                draft: pr["isDraft"].as_bool(),
            })
        })
        .take(MAX_OPEN_PRS)
        .collect()
}

/// Changed old-side line ranges from a unified diff of any context size.
///
/// Returns `None` when the diff is too large to be precise about. A created,
/// deleted, binary or mode-only file change is recorded as the whole file, so
/// two sessions creating the same path read as conflicting (add/add).
pub(crate) fn parse_unified_diff(text: &str) -> Option<FileRanges> {
    if text.len() > MAX_DIFF_BYTES {
        return None;
    }
    let mut ranges = FileRanges::new();
    let mut old_path: Option<String> = None;
    let mut path: Option<String> = None;
    let mut file_has_hunk = false;
    let mut next_old: u32 = 0;
    // Lines of the current hunk still to read on each side. A hunk ends when
    // both reach zero, so a removed line whose text starts with `-- ` is never
    // mistaken for a file header.
    let mut old_left: u32 = 0;
    let mut new_left: u32 = 0;
    // True right after removed lines: an insertion there replaces them rather
    // than adding a change of its own.
    let mut replacing = false;

    fn mark(ranges: &mut FileRanges, path: &Option<String>, span: (u32, u32)) {
        if let Some(path) = path {
            ranges.entry(path.clone()).or_default().push(span);
        }
    }

    for line in text.lines() {
        if old_left > 0 || new_left > 0 {
            match line.as_bytes().first() {
                Some(b' ') => {
                    replacing = false;
                    next_old = next_old.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
                Some(b'-') => {
                    mark(&mut ranges, &path, (next_old, next_old));
                    next_old = next_old.saturating_add(1);
                    old_left = old_left.saturating_sub(1);
                    replacing = true;
                }
                // An insertion sits between two old lines.
                Some(b'+') => {
                    if !replacing {
                        mark(&mut ranges, &path, (next_old.saturating_sub(1), next_old));
                    }
                    new_left = new_left.saturating_sub(1);
                }
                _ => {}
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if !file_has_hunk {
                mark(&mut ranges, &path, WHOLE_FILE);
            }
            // `a/<path> b/<path>`; refined by the `+++` header when present.
            path = rest
                .rsplit_once(" b/")
                .map(|(_, new)| new.to_string())
                .or_else(|| rest.strip_prefix("a/").map(str::to_string));
            old_path = None;
            file_has_hunk = false;
        } else if let Some(old) = line.strip_prefix("--- ") {
            old_path = old.strip_prefix("a/").map(str::to_string);
        } else if let Some(new) = line.strip_prefix("+++ ") {
            match new.strip_prefix("b/") {
                Some(new) => path = Some(new.to_string()),
                // Deleted file: the old path is the one both sides share.
                None => path = old_path.clone().or(path.take()),
            }
            // A created or deleted file is a whole-file change even though the
            // diff carries a hunk for its contents: two sessions creating the
            // same path conflict (add/add).
            if old_path.is_none() || new == "/dev/null" {
                mark(&mut ranges, &path, WHOLE_FILE);
            }
        } else if let Some(header) = line.strip_prefix("@@ ") {
            let mut sides = header.split_whitespace();
            let (Some(old), Some(new)) = (
                sides.next().and_then(|side| side.strip_prefix('-')),
                sides.next().and_then(|side| side.strip_prefix('+')),
            ) else {
                continue;
            };
            let count = |side: &str| -> Option<(u32, u32)> {
                Some(match side.split_once(',') {
                    Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
                    None => (side.parse().ok()?, 1),
                })
            };
            let (start, old_count) = count(old)?;
            let (_, new_count) = count(new)?;
            // `-a,0` means the change sits after line `a`.
            next_old = if old_count == 0 { start + 1 } else { start };
            old_left = old_count;
            new_left = new_count;
            replacing = false;
            file_has_hunk = true;
        }
    }
    if !file_has_hunk {
        mark(&mut ranges, &path, WHOLE_FILE);
    }
    if ranges.len() > MAX_FILES_PER_DIFF {
        return None;
    }
    for spans in ranges.values_mut() {
        spans.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(spans.len());
        for &(start, end) in spans.iter() {
            match merged.last_mut() {
                Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        merged.dedup();
        *spans = merged;
    }
    Some(ranges)
}

/// Whether any span of `left` lies within [`ADJACENT_LINES`] of one in `right`.
pub(crate) fn spans_conflict(left: &[(u32, u32)], right: &[(u32, u32)]) -> bool {
    left.iter().any(|&(a_start, a_end)| {
        right.iter().any(|&(b_start, b_end)| {
            a_start <= b_end.saturating_add(ADJACENT_LINES)
                && b_start <= a_end.saturating_add(ADJACENT_LINES)
        })
    })
}

/// Compare one session's ranges with one PR's.
fn display_ranges(ranges: &[(u32, u32)]) -> (Vec<PrOverlapLineRange>, bool) {
    if ranges.contains(&WHOLE_FILE) {
        return (vec![PrOverlapLineRange::WholeFile], false);
    }
    let truncated = ranges.len() > MAX_REPORTED_RANGES_PER_SIDE;
    let displayed = ranges
        .iter()
        .take(MAX_REPORTED_RANGES_PER_SIDE)
        .map(|&(start, end)| PrOverlapLineRange::Lines { start, end })
        .collect();
    (displayed, truncated)
}

fn compare(
    session: &FileRanges,
    pr: &FileRanges,
    pull_request_basis: PrOverlapRangeBasis,
) -> Option<(Vec<String>, bool, PrOverlapLineDetails)> {
    let mut files = Vec::new();
    let mut conflicting = false;
    let mut line_files = Vec::new();
    let mut truncated = false;
    for (path, spans) in session {
        if let Some(other) = pr.get(path) {
            files.push(path.clone());
            conflicting |= spans_conflict(spans, other);
            if line_files.len() < MAX_REPORTED_RANGE_FILES {
                let (session_ranges, session_truncated) = display_ranges(spans);
                let (pr_ranges, pr_truncated) = display_ranges(other);
                truncated |= session_truncated || pr_truncated;
                line_files.push(PrOverlapPathRanges {
                    path: path.clone(),
                    session_old_side: session_ranges,
                    pull_request_old_side: pr_ranges,
                });
            } else {
                truncated = true;
            }
        }
    }
    (!files.is_empty()).then_some((
        files,
        conflicting,
        PrOverlapLineDetails {
            files: line_files,
            truncated,
            pull_request_basis,
        },
    ))
}

fn wait() -> QueueWait {
    QueueWait::Seconds(60)
}

impl Broker {
    /// Make the cached open-PR listing unusable after a coordinated command
    /// may have changed which PRs are open or which base/head the listing
    /// describes. This typed sentinel is deliberately stale and has no base,
    /// so the next overlap check refreshes it through the normal bounded path.
    pub(crate) fn invalidate_cached_open_pr_listing(&self) {
        crate::warn_unrecorded(
            "invalidate the cached open pull request listing",
            self.store_ref()
                .meta_set(OPEN_PRS_KEY, INVALIDATED_OPEN_PRS),
        );
    }

    /// The committed change of `branch_ref` against the default branch.
    fn ranges_for_head(&self, default: &TrackedDefault, head: &str) -> Option<FileRanges> {
        let repo = self.repo_handle();
        // Use the captured commit, not a tracking ref that a concurrent fetch
        // can move before the result is stored under this base identity.
        let base = repo.merge_base(&default.commit, head).ok()?;
        if base == head {
            return Some(FileRanges::new());
        }
        parse_unified_diff(&repo.unified_diff_zero(&base, head).ok()?)
    }

    fn cached_listing(&self) -> Option<OpenPrListing> {
        let text = self.store_ref().meta_get(OPEN_PRS_KEY).ok()??;
        serde_json::from_str(&text).ok()
    }

    /// Open PR numbers by head branch, from the cached listing only.
    pub(crate) fn cached_open_prs_by_head(&self) -> BTreeMap<String, i64> {
        self.cached_listing()
            .map(|listing| {
                listing
                    .prs
                    .into_iter()
                    .map(|pr| (pr.head, pr.number))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn cached_ranges(&self, pr: &OpenPr, base_oid: &str) -> Option<FileRanges> {
        let head_oid = pr.head_oid.as_deref()?;
        let text = self.store_ref().meta_get(&ranges_key(pr.number)).ok()??;
        let cached: CachedRanges = serde_json::from_str(&text).ok()?;
        (cached.head_oid == head_oid && cached.base_oid.as_deref() == Some(base_oid))
            .then_some(cached.ranges)
    }

    /// Compare explicit planned paths with cached open-PR changed paths.
    /// Reads only the broker cache; it never inspects Git history or calls GitHub.
    pub(crate) fn cached_planned_path_pr_overlaps(
        &self,
        session: &crate::Session,
        planned_leases: &[crate::Lease],
        now_ms: i64,
    ) -> Option<PlannedPathPrOverlapCheck> {
        let paths = planned_leases
            .iter()
            .map(|lease| lease.path.as_str())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return None;
        }

        let unavailable = |warning: String, listed_at_ms| PlannedPathPrOverlapCheck {
            cache_available: false,
            overlaps: Vec::new(),
            unknown_prs: Vec::new(),
            listed_at_ms,
            checked_open_pr_limit: MAX_OPEN_PRS,
            listing_may_be_truncated: false,
            warning: Some(warning),
        };
        let Some(default) = tracked_default(self.repo_handle()) else {
            return Some(unavailable(
                "the current default branch is unavailable from local tracking refs".into(),
                None,
            ));
        };
        let Some(listing) = self.cached_listing() else {
            return Some(unavailable(
                "no readable cached open-PR listing is available; refresh it with broker push"
                    .into(),
                None,
            ));
        };
        if listing.base != default.branch {
            return Some(unavailable(
                format!(
                    "the cached PR listing is for base {}, but the local default is {}",
                    listing.base, default.branch
                ),
                Some(listing.fetched_at_ms),
            ));
        }
        if listing.fetched_at_ms > now_ms {
            return Some(unavailable(
                "the cached open-PR listing is dated in the future; refresh it with broker push"
                    .into(),
                Some(listing.fetched_at_ms),
            ));
        }
        if now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS {
            return Some(unavailable(
                "the cached open-PR listing is older than 24 hours; refresh it with broker push"
                    .into(),
                Some(listing.fetched_at_ms),
            ));
        }

        let mut check = PlannedPathPrOverlapCheck {
            cache_available: true,
            overlaps: Vec::new(),
            unknown_prs: Vec::new(),
            listed_at_ms: Some(listing.fetched_at_ms),
            checked_open_pr_limit: MAX_OPEN_PRS,
            listing_may_be_truncated: listing.prs.len() >= MAX_OPEN_PRS,
            warning: None,
        };
        for pr in other_open_prs(&listing, &session.branch).take(MAX_OPEN_PRS) {
            let Some(ranges) = self.cached_ranges(pr, &default.commit) else {
                check.unknown_prs.push(pr.number);
                continue;
            };
            let files = ranges
                .keys()
                .filter(|file| {
                    paths
                        .iter()
                        .any(|path| crate::leases::paths_overlap(path, file))
                })
                .cloned()
                .collect::<Vec<_>>();
            if !files.is_empty() {
                check.overlaps.push(PlannedPathPrOverlap {
                    pr: pr.number,
                    url: pr.url.clone(),
                    files,
                });
            }
        }
        Some(check)
    }

    /// A PR's ranges from the commit GitHub reported as its head, when that
    /// commit is on this machine. No ref has to name it: a pruned or moved
    /// remote-tracking ref says nothing about the commit. Without a reported
    /// head, the remote-tracking ref is the best answer.
    fn local_pr_ranges(&self, default: &TrackedDefault, pr: &OpenPr) -> Option<FileRanges> {
        let reference = match pr.head_oid.as_deref() {
            Some(oid) if oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()) => {
                oid.to_string()
            }
            Some(_) => return None,
            None => format!("refs/remotes/{}/{}", default.remote, pr.head),
        };
        let local = self.repo_handle().resolve_ref(&reference)?;
        self.ranges_for_head(default, &local)
    }

    fn run_github_read(
        &mut self,
        session_id: i64,
        repository: &str,
        scope: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Option<String> {
        let report = self
            .run_coordinated_operation_at_with_wait(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Github,
                    repository: Some(repository.to_string()),
                    resolved_target: None,
                    scope: Some(scope),
                    declared_effect: Some(OperationEffect::Read),
                    destructive_confirmed: false,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: None,
                    args,
                },
                cwd,
                wait(),
            )
            .ok()?;
        if !report.ok() {
            return None;
        }
        complete_github_read_output(report.stdout, report.stdout_truncated)
    }

    /// Refresh the open-PR listing and the PR ranges a push needs, then
    /// compare. Called by `broker push` after it published; every failure
    /// degrades to "unknown" and never fails the push.
    ///
    /// Also returns the session's own open PR when this call fetched the
    /// listing and it names one ([`listed_session_pr`]).
    pub(crate) fn check_pr_overlaps_for_push(
        &mut self,
        session_id: i64,
        branch: &str,
        head: &str,
        repository: &str,
        cwd: &Path,
        now_ms: i64,
    ) -> (PrOverlapCheck, Option<ListedSessionPr>) {
        let Some(default) = tracked_default(self.repo_handle()) else {
            return (PrOverlapCheck::default(), None);
        };
        let mut fetched_listing = false;
        let listing = match self.cached_listing() {
            Some(listing)
                if listing.repository.as_deref() == Some(repository)
                    && listing.base == default.branch
                    && listing.fetched_at_ms <= now_ms
                    && now_ms.saturating_sub(listing.fetched_at_ms) < LIST_REUSE_MS =>
            {
                Some(listing)
            }
            _ => {
                let _span = crate::phase_telemetry::span("push_overlap_listing");
                fetched_listing = true;
                self.run_github_read(
                    session_id,
                    repository,
                    format!("pr-overlap:pr-list:{}", default.branch),
                    vec![
                        "pr".into(),
                        "list".into(),
                        "--state".into(),
                        "open".into(),
                        "--base".into(),
                        default.branch.clone(),
                        "--limit".into(),
                        MAX_OPEN_PRS.to_string(),
                        "--json".into(),
                        "number,url,state,headRefName,headRefOid,isDraft".into(),
                    ],
                    cwd,
                )
                .map(|stdout| OpenPrListing {
                    repository: Some(repository.to_owned()),
                    fetched_at_ms: now_ms,
                    base: default.branch.clone(),
                    prs: parse_open_prs(&stdout),
                })
            }
        };
        let Some(listing) = listing else {
            return (
                PrOverlapCheck {
                    listing_unavailable: true,
                    ..Default::default()
                },
                None,
            );
        };
        let session_pr = listed_session_pr(&listing, branch, fetched_listing);
        if let Ok(text) = serde_json::to_string(&listing) {
            // The cache only saves the next command a `gh` call; the check
            // this push reports is already computed.
            crate::warn_unrecorded(
                "cache the open pull request listing",
                self.store_ref().meta_set(OPEN_PRS_KEY, &text),
            );
        }
        let Some(session_ranges) = self.ranges_for_head(&default, head) else {
            return (
                PrOverlapCheck {
                    unknown_prs: listing.prs.iter().map(|pr| pr.number).collect(),
                    listed_at_ms: Some(listing.fetched_at_ms),
                    ..Default::default()
                },
                session_pr,
            );
        };
        let mut gh_budget = MAX_GH_DIFFS_PER_PUSH;
        let mut check = PrOverlapCheck {
            listed_at_ms: Some(listing.fetched_at_ms),
            ..Default::default()
        };
        for pr in listing.prs.iter().filter(|pr| pr.head != branch) {
            let mut pull_request_basis = PrOverlapRangeBasis::TrackedDefaultMergeBase;
            let ranges = match self.cached_ranges(pr, &default.commit) {
                Some(ranges) => Some(ranges),
                None => {
                    let mut fresh = {
                        let _span = crate::phase_telemetry::span("push_overlap_local_diff");
                        self.local_pr_ranges(&default, pr)
                    };
                    // Provider diffs do not prove their base matches our local
                    // tracking ref, so only local diffs may populate this cache.
                    let local_base_verified = fresh.is_some();
                    if fresh.is_none() && gh_budget > 0 {
                        gh_budget -= 1;
                        let _span = crate::phase_telemetry::span("push_overlap_provider_diff");
                        fresh = self
                            .run_github_read(
                                session_id,
                                repository,
                                format!("pr-overlap:pr-diff:{}", pr.number),
                                vec!["pr".into(), "diff".into(), pr.number.to_string()],
                                cwd,
                            )
                            .and_then(|diff| parse_unified_diff(&diff));
                        if fresh.is_some() {
                            pull_request_basis = PrOverlapRangeBasis::ProviderDiff;
                        }
                    }
                    if local_base_verified
                        && let (Some(ranges), Some(head_oid)) = (&fresh, &pr.head_oid)
                        && let Ok(text) = serde_json::to_string(&CachedRanges {
                            head_oid: head_oid.clone(),
                            base_oid: Some(default.commit.clone()),
                            ranges: ranges.clone(),
                        })
                    {
                        crate::warn_unrecorded(
                            "cache an open pull request's changed lines",
                            self.store_ref().meta_set(&ranges_key(pr.number), &text),
                        );
                    }
                    fresh
                }
            };
            match ranges {
                Some(ranges) => {
                    if let Some((files, conflicting_hunks, line_ranges)) =
                        compare(&session_ranges, &ranges, pull_request_basis)
                    {
                        check.overlaps.push(PrOverlap {
                            pr: pr.number,
                            url: pr.url.clone(),
                            files,
                            conflicting_hunks,
                            line_ranges: Some(line_ranges),
                        });
                    }
                }
                None => check.unknown_prs.push(pr.number),
            }
        }
        if let Some(listing) = self.store_ref().meta_get(OPEN_PRS_KEY).ok().flatten() {
            let mut cached_check = check.clone();
            for overlap in &mut cached_check.overlaps {
                overlap.files.truncate(5);
            }
            let recorded = RecordedPrOverlap {
                head: head.into(),
                baseline: default.commit.clone(),
                baseline_ref: default.tracking_ref.clone(),
                listing,
                check: cached_check,
            };
            if let Ok(raw) = serde_json::to_string(&recorded) {
                crate::warn_unrecorded(
                    "record PR overlap check",
                    self.store_ref().meta_set(&checked_key(session_id), &raw),
                );
            }
        }
        (check, session_pr)
    }

    /// Compare a session with the open PRs using only cached listings, cached
    /// PR ranges and local refs. No network: `status` and `start` call this.
    pub(crate) fn cached_pr_overlaps(
        &self,
        session: &crate::Session,
        now_ms: i64,
    ) -> Option<PrOverlapCheck> {
        let default = tracked_default(self.repo_handle())?;
        let listing = self.cached_listing()?;
        if listing.base != default.branch
            || listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return None;
        }
        let head = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", session.branch))?;
        let session_ranges = self.ranges_for_head(&default, &head)?;
        if session_ranges.is_empty() {
            return None;
        }
        let mut check = PrOverlapCheck {
            listed_at_ms: Some(listing.fetched_at_ms),
            ..Default::default()
        };
        for pr in other_open_prs(&listing, &session.branch) {
            let ranges = self
                .cached_ranges(pr, &default.commit)
                .or_else(|| self.local_pr_ranges(&default, pr));
            match ranges {
                Some(ranges) => {
                    if let Some((files, conflicting_hunks, line_ranges)) = compare(
                        &session_ranges,
                        &ranges,
                        PrOverlapRangeBasis::TrackedDefaultMergeBase,
                    ) {
                        check.overlaps.push(PrOverlap {
                            pr: pr.number,
                            url: pr.url.clone(),
                            files,
                            conflicting_hunks,
                            line_ranges: Some(line_ranges),
                        });
                    }
                }
                None => check.unknown_prs.push(pr.number),
            }
        }
        Some(check)
    }

    /// One `session.pr-overlap` advice row per live session whose change
    /// touches an open PR, from cached data only.
    pub(crate) fn recorded_pr_overlap_advice(
        &self,
        now_ms: i64,
        baseline: &str,
        baseline_ref: &str,
    ) -> Vec<StatusAdvice> {
        let Some(listing_raw) = self.store_ref().meta_get(OPEN_PRS_KEY).ok().flatten() else {
            return Vec::new();
        };
        let Ok(listing) = serde_json::from_str::<OpenPrListing>(&listing_raw) else {
            return Vec::new();
        };
        if listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return Vec::new();
        }
        // A repository without origin/HEAD labels its publication baseline
        // HEAD; use its configured upstream rather than treating that alias
        // as a different default branch or guessing a branch name.
        let actual = if baseline_ref == "HEAD" {
            tracked_default(self.repo_handle())
        } else {
            None
        };
        let baseline = actual
            .as_ref()
            .map(|d| d.commit.as_str())
            .unwrap_or(baseline);
        let baseline_ref = actual
            .as_ref()
            .map(|d| d.tracking_ref.as_str())
            .unwrap_or(baseline_ref);
        let Some(tips) = self.repo_handle().local_branch_tips() else {
            return Vec::new();
        };
        let Ok(sessions) = self.store_ref().live_sessions() else {
            return Vec::new();
        };
        sessions
            .into_iter()
            .filter_map(|session| {
                let raw = self
                    .store_ref()
                    .meta_get(&checked_key(session.id))
                    .ok()
                    .flatten()?;
                let recorded: RecordedPrOverlap = serde_json::from_str(&raw).ok()?;
                if recorded.baseline != baseline
                    || recorded.baseline_ref != baseline_ref
                    || recorded.listing != listing_raw
                    || tips.get(&format!("refs/heads/{}", session.branch)) != Some(&recorded.head)
                {
                    return None;
                }
                let mut row = overlap_advice(session.id, &recorded.check)?;
                row.evidence.push(format!(
                    "recorded at push; PR listing timestamp: {}",
                    listing.fetched_at_ms
                ));
                Some(row)
            })
            .collect()
    }

    /// Cached observations only. Unknown or oversized owner sets are not
    /// evidence that nobody is tending a PR. No session-history/branch scan.
    pub(crate) fn inactive_pr_owner_advice(
        &self,
        now_ms: i64,
        agents: &[crate::AgentView],
    ) -> Vec<StatusAdvice> {
        let Some(listing) = self.cached_listing() else {
            return Vec::new();
        };
        if listing.fetched_at_ms <= 0
            || listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return Vec::new();
        }
        let Some(repository) = listing
            .repository
            .as_deref()
            .filter(|name| !name.is_empty())
        else {
            return Vec::new();
        };
        let derived = agents
            .iter()
            .map(|agent| (agent.session.id, agent.derived_status))
            .collect();
        let active_branches = agents
            .iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    crate::SessionStatus::Active | crate::SessionStatus::Idle
                )
            })
            .map(|agent| agent.session.branch.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let mut seen = std::collections::BTreeSet::new();
        listing.prs.iter().take(MAX_OPEN_PRS).filter_map(|pr| {
            if !seen.insert(pr.number) || pr.number <= 0 || active_branches.contains(pr.head.as_str()) {
                return None;
            }
            let owners = self.store_ref().pull_request_owner_cleanup_states(repository, pr.number).ok()?;
            if !all_pr_owners_inactive(&owners, &derived) {
                return None;
            }
            Some(StatusAdvice {
                id: "pr.inactive-recorded-owners",
                severity: StatusAdviceSeverity::Warning,
                reason: "all recorded PR owners are inactive",
                summary: format!("cached open PR #{} has no active recorded owner; review or reassign it", pr.number),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![
                    format!("repository: {repository}; PR #{}; head branch: {}", pr.number, pr.head),
                    format!("cached listing timestamp: {}; checked at most {MAX_OPEN_PRS} PRs; listing may be incomplete", listing.fetched_at_ms),
                    format!("recorded owner sessions: {}", owners.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(", ")),
                    "Closed, cleaned, stale or exited recorded owners; this cached observation does not establish that the PR remains open now.".into(),
                ],
                commands: Vec::new(),
            })
        }).collect()
    }

    pub(crate) fn pr_overlap_advice(&self, now_ms: i64) -> Vec<StatusAdvice> {
        let Ok(sessions) = self.store_ref().live_sessions() else {
            return Vec::new();
        };
        let mut advice = Vec::new();
        for session in sessions {
            let Some(check) = self.cached_pr_overlaps(&session, now_ms) else {
                continue;
            };
            if let Some(row) = overlap_advice(session.id, &check) {
                advice.push(row);
            }
        }
        advice
    }
}

impl Broker {
    /// The one-line heads-up `start` and `adopt` print when a session already
    /// has committed work that overlaps an open PR. A fresh session has no
    /// change yet, so this is silent for it.
    pub(crate) fn pr_overlap_heads_up(&self, session: &crate::Session) -> Option<String> {
        heads_up(&self.cached_pr_overlaps(session, crate::clock::epoch_ms())?)
    }
}

fn all_pr_owners_inactive(
    owners: &[(i64, Option<crate::SessionCleanupState>)],
    derived: &BTreeMap<i64, crate::SessionStatus>,
) -> bool {
    !owners.is_empty()
        && owners.len() <= 100
        && owners.iter().all(|(id, state)| match state {
            Some(crate::SessionCleanupState::Closed | crate::SessionCleanupState::Cleaned) => true,
            Some(crate::SessionCleanupState::Open) => matches!(
                derived.get(id),
                Some(crate::SessionStatus::Stale | crate::SessionStatus::Exited)
            ),
            None => false,
        })
}

/// The one-line heads-up text, when there is anything to say.
fn heads_up(check: &PrOverlapCheck) -> Option<String> {
    let first = check
        .overlaps
        .iter()
        .find(|overlap| overlap.conflicting_hunks)
        .or_else(|| check.overlaps.first())?;
    Some(format!(
        "Heads-up: open PR #{} {} {} ({}){}",
        first.pr,
        if first.conflicting_hunks {
            "changes the same lines in"
        } else {
            "touches"
        },
        first.files.first().map(String::as_str).unwrap_or_default(),
        first.url,
        match check.overlaps.len() {
            1 => String::new(),
            more => format!(
                "; {} more open PR(s) overlap -- see broker status",
                more - 1
            ),
        }
    ))
}

fn overlap_advice(session_id: i64, check: &PrOverlapCheck) -> Option<StatusAdvice> {
    if check.overlaps.is_empty() {
        return None;
    }
    let conflicting = check
        .overlaps
        .iter()
        .filter(|overlap| overlap.conflicting_hunks)
        .collect::<Vec<_>>();
    let severity = if conflicting.is_empty() {
        StatusAdviceSeverity::Info
    } else {
        StatusAdviceSeverity::Warning
    };
    let named = |overlaps: &[&PrOverlap]| {
        overlaps
            .iter()
            .take(3)
            .map(|overlap| format!("#{}", overlap.pr))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let all = check.overlaps.iter().collect::<Vec<_>>();
    let summary = if conflicting.is_empty() {
        format!(
            "session {session_id} touches files that open PR(s) {} also change, on different lines",
            named(&all)
        )
    } else {
        format!(
            "session {session_id} changes the same lines as open PR(s) {}; expect a conflict \
             when one of them merges",
            named(&conflicting)
        )
    };
    let commands = check
        .overlaps
        .iter()
        .take(3)
        .map(|overlap| {
            if overlap.conflicting_hunks {
                format!(
                    "rebase after #{} merges, or coordinate with #{}",
                    overlap.pr, overlap.pr
                )
            } else {
                format!("coordinate with #{} if the changes interact", overlap.pr)
            }
        })
        .collect();
    Some(StatusAdvice {
        id: "session.pr-overlap",
        severity,
        reason: "the session's change overlaps an open pull request",
        summary,
        session_id: Some(session_id),
        queue_entry_id: None,
        evidence: check
            .overlaps
            .iter()
            .take(3)
            .map(|overlap| {
                format!(
                    "#{} {}: {}",
                    overlap.pr,
                    overlap.url,
                    overlap
                        .files
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .collect(),
        commands,
    })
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
            {"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isDraft":true}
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
        let no_draft_flag =
            listing(r#"[{"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine"}]"#);
        assert_eq!(
            listed_session_pr(&no_draft_flag, "agent/mine", true),
            None,
            "without isDraft the review decision cannot be made from the listing"
        );
        let twice = listing(
            r#"[
            {"number":7,"url":"u7","state":"OPEN","headRefName":"agent/mine","isDraft":false},
            {"number":8,"url":"u8","state":"OPEN","headRefName":"agent/mine","isDraft":false}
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
