//! Lease refresh, overlap detection, and ignore rules (Phase 3).
//!
//! Leases are advisory in v0: overlaps warn, never block (an advanced
//! lease policy engine is an explicit non-goal). Implicit leases are
//! derived from each session's diff against its recorded base; explicit
//! leases are user claims, optionally with TTL. A lease path ending in
//! `/` is a directory claim and overlaps everything under it.

use crate::types::{Lease, LeaseKind, SessionStatus};
use std::collections::HashSet;
use std::path::Path;

mod coverage;
mod ignore_rules;
mod next_actions;

pub(crate) use coverage::exact_directory_claim_warning;
pub use coverage::plan_lease_coverage;
pub(crate) use next_actions::planned_lease_next_actions;

/// Files whose concurrent modification is expected and harmless —
/// lockfiles regenerate deterministically, so two sessions touching only
/// a lockfile must not warn (issue #14). Mirrors the autofixer safety
/// list (`aethyme_quality::fix::safety::LOCK_FILES`, ported from
/// `src/autofixers/safety.py` in retirement Phase 5) plus broker/engine
/// artifacts.
const DEFAULT_IGNORED_FILENAMES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "Gemfile.lock",
    "Pipfile.lock",
    "poetry.lock",
    "composer.lock",
    "Cargo.lock",
    "go.sum",
    "uv.lock",
];

/// Directory prefixes never leased (generated/derived trees plus the
/// broker's own state directory).
const DEFAULT_IGNORED_PREFIXES: &[&str] = &[".aethyme/", "node_modules/", "dist/", "build/"];

/// Ignore rules applied before paths become implicit leases. Extra
/// entries come from `.aethyme/config.toml` (`[leases] ignore = [...]`): an
/// entry ending in `/` is a directory prefix, an entry containing `/` is an
/// exact repository-relative path, and any other entry is a file name that
/// matches in every directory.
#[derive(Debug, Clone, Default)]
pub struct LeaseIgnoreRules {
    extra_filenames: Vec<String>,
    extra_prefixes: Vec<String>,
    extra_paths: Vec<String>,
}

/// One detected overlap: two live sessions holding leases on the same
/// path or on nesting paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub struct Overlap {
    /// Lower session id first — the pair is unordered.
    pub session_a: i64,
    pub session_b: i64,
    /// The narrower of the two overlapping paths.
    pub path: String,
}

/// Whether two lease-style paths overlap. Shared with the post-commit
/// conflict radar, which compares commit paths against lease paths.
pub(crate) fn paths_overlap(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // Directory claims end in '/'; a claim covers everything under it.
    (a.ends_with('/') && b.starts_with(a)) || (b.ends_with('/') && a.starts_with(b))
}

/// A proposed edit path and the explicit lease that covers it, if any.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeaseCoverageEntry {
    pub path: String,
    pub covered_by: Option<String>,
    /// The path matches `[leases] ignore` (or a default ignored file), so the
    /// guard never asks for a claim on it and it is not missing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
    /// Exact-file claim to add when the path is not covered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact_claim: Option<String>,
    /// Narrowest recursive directory claim that covers this path, when it
    /// has a repository-relative parent directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recursive_claim: Option<String>,
}

/// Read-only coverage result for a proposed set of edit paths.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeaseCoverageReport {
    pub session_id: i64,
    pub paths: Vec<LeaseCoverageEntry>,
    pub missing_count: usize,
}

/// Pairwise overlap detection over active leases. O(n²) over leases held
/// by *different* sessions — fine at the 15-session design ceiling.
pub fn detect_overlaps(leases: &[Lease]) -> Vec<Overlap> {
    let mut seen = HashSet::new();
    let mut overlaps = Vec::new();
    for (i, a) in leases.iter().enumerate() {
        for b in &leases[i + 1..] {
            if a.session_id == b.session_id || !paths_overlap(&a.path, &b.path) {
                continue;
            }
            let (low, high) = if a.session_id < b.session_id {
                (a.session_id, b.session_id)
            } else {
                (b.session_id, a.session_id)
            };
            // Report the narrower path (the file, not the dir claim).
            let path = if a.path.len() >= b.path.len() {
                a.path.clone()
            } else {
                b.path.clone()
            };
            if seen.insert((low, high, path.clone())) {
                overlaps.push(Overlap {
                    session_a: low,
                    session_b: high,
                    path,
                });
            }
        }
    }
    overlaps.sort();
    overlaps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mockup's generated files conflict in every pair of sessions that
    /// touches the design system: they must be ignorable by exact path,
    /// without ignoring every same-named file elsewhere.
    #[test]
    fn ignore_entries_are_prefixes_exact_paths_or_file_names() {
        let rules = LeaseIgnoreRules::from_config_text(
            "[leases]\nignore = [\"backend/core/generated/\", \"config/design-system-export.json\", \"i18n-cdn-manifest.json\"]\n",
        );
        assert!(rules.is_ignored("backend/core/generated/design-system-manifest.json"));
        assert!(rules.is_ignored("config/design-system-export.json"));
        assert!(!rules.is_ignored("other/design-system-export.json"));
        assert!(rules.is_ignored("public/i18n-cdn-manifest.json"));
        assert!(!rules.is_ignored("config/design-system-manifest.json"));
    }
    use crate::types::LeaseKind;

    fn lease(session_id: i64, path: &str) -> Lease {
        Lease {
            id: 0,
            session_id,
            path: path.into(),
            kind: LeaseKind::Implicit,
            created_at: 0,
            expires_at: None,
            released_at: None,
        }
    }

    fn explicit_lease(session_id: i64, path: &str) -> Lease {
        Lease {
            kind: LeaseKind::Explicit,
            ..lease(session_id, path)
        }
    }

    #[test]
    fn ignore_rules_cover_lockfiles_and_prefixes() {
        let rules = LeaseIgnoreRules::default();
        assert!(rules.is_ignored("pnpm-lock.yaml"));
        assert!(rules.is_ignored("packages/app/Cargo.lock"));
        assert!(rules.is_ignored(".aethyme/broker.db"));
        assert!(rules.is_ignored("node_modules/x/index.js"));
        assert!(!rules.is_ignored("src/auth.py"));
        assert!(!rules.is_ignored("locksmith.rs"));
    }

    #[test]
    fn overlap_matrix() {
        // Same file across sessions → overlap.
        let overlaps = detect_overlaps(&[lease(1, "src/auth.py"), lease(2, "src/auth.py")]);
        assert_eq!(overlaps.len(), 1);
        assert_eq!(overlaps[0].path, "src/auth.py");

        // Dir claim vs file under it (both directions).
        let overlaps = detect_overlaps(&[lease(1, "src/auth/"), lease(2, "src/auth/token.py")]);
        assert_eq!(overlaps.len(), 1);
        assert_eq!(overlaps[0].path, "src/auth/token.py");

        // Same session never overlaps itself; disjoint paths never overlap.
        assert!(detect_overlaps(&[lease(1, "a.py"), lease(1, "a.py")]).is_empty());
        assert!(detect_overlaps(&[lease(1, "src/a.py"), lease(2, "src/b.py")]).is_empty());
        // Prefix without dir marker is NOT an overlap (src vs src2 hazard).
        assert!(detect_overlaps(&[lease(1, "src"), lease(2, "src2/b.py")]).is_empty());

        // Duplicate pairs collapse.
        let overlaps = detect_overlaps(&[
            lease(1, "src/auth.py"),
            lease(2, "src/auth.py"),
            lease(2, "src/auth.py"),
        ]);
        assert_eq!(overlaps.len(), 1);
    }

    #[test]
    fn lease_coverage_distinguishes_exact_and_recursive_claims() {
        let paths = vec![
            "src/file.rs".to_string(),
            "src/other.rs".to_string(),
            "src2/file.rs".to_string(),
        ];
        let leases = [
            explicit_lease(1, "src/file.rs"),
            explicit_lease(1, "src2/"),
            explicit_lease(2, "src/"),
        ];

        let report = plan_lease_coverage(1, &paths, &leases, &LeaseIgnoreRules::default());
        assert_eq!(report.missing_count, 1);
        assert_eq!(report.paths[0].covered_by.as_deref(), Some("src/file.rs"));
        assert_eq!(report.paths[1].covered_by, None);
        assert_eq!(report.paths[1].exact_claim.as_deref(), Some("src/other.rs"));
        assert_eq!(report.paths[1].recursive_claim.as_deref(), Some("src/"));
        assert_eq!(report.paths[2].covered_by.as_deref(), Some("src2/"));
    }

    #[test]
    fn lease_coverage_does_not_treat_implicit_or_foreign_claims_as_authority() {
        let report = plan_lease_coverage(
            1,
            &["src/file.rs".to_string()],
            &[lease(1, "src/"), explicit_lease(2, "src/")],
            &LeaseIgnoreRules::default(),
        );

        assert_eq!(report.missing_count, 1);
        assert_eq!(report.paths[0].exact_claim.as_deref(), Some("src/file.rs"));
        assert_eq!(report.paths[0].recursive_claim.as_deref(), Some("src/"));
    }

    #[test]
    fn lease_coverage_does_not_ask_for_claims_on_ignored_paths() {
        let rules = LeaseIgnoreRules::from_config_text("[leases]\nignore = [\"generated/\"]\n");
        let report = plan_lease_coverage(
            1,
            &[
                "generated/schema.json".to_string(),
                "src/file.rs".to_string(),
            ],
            &[],
            &rules,
        );

        assert_eq!(report.missing_count, 1, "{report:?}");
        assert!(report.paths[0].ignored);
        assert_eq!(report.paths[0].exact_claim, None);
        assert_eq!(report.paths[0].recursive_claim, None);
        assert!(!report.paths[1].ignored);
        assert_eq!(report.paths[1].exact_claim.as_deref(), Some("src/file.rs"));
    }

    #[test]
    fn claiming_an_existing_directory_without_slash_warns_it_is_exact() {
        assert!(
            exact_directory_claim_warning("packages/plugin-utils", true)
                .unwrap()
                .contains("append /")
        );
        assert_eq!(
            exact_directory_claim_warning("packages/plugin-utils/", true),
            None
        );
        assert_eq!(exact_directory_claim_warning("src/file.rs", false), None);
    }

    #[test]
    fn serialized_lease_reports_its_scope() {
        let exact = serde_json::to_value(lease(1, "src/file.rs")).unwrap();
        let recursive = serde_json::to_value(lease(1, "src/")).unwrap();
        assert_eq!(exact["scope"], "exact");
        assert_eq!(recursive["scope"], "recursive_directory");
    }

    #[test]
    fn planned_conflict_actions_preserve_identity_and_replace_only_stale_sessions() {
        let active = planned_lease_next_actions(
            "/tmp/owner worktree",
            5,
            SessionStatus::Active,
            "src/owned file.rs",
        );
        assert_eq!(active.len(), 2);
        assert!(active[0].contains("adopt '/tmp/owner worktree' --reuse"));
        assert!(active[0].contains("--path 'src/owned file.rs'"));
        assert!(
            active
                .iter()
                .all(|action| !action.contains("--replace-stale"))
        );
        assert!(
            active
                .iter()
                .all(|action| !action.contains("--reuse --session"))
        );

        let stale =
            planned_lease_next_actions("/tmp/owner", 5, SessionStatus::Stale, "src/owned.rs");
        assert_eq!(stale.len(), 3);
        assert!(stale[1].contains("adopt /tmp/owner --replace-stale"));
        assert!(stale[2].contains("leases plan src/owned.rs --session 5 --json"));
    }
}
