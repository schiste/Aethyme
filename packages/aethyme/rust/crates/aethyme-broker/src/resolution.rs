//! Bounded resolution requests and exact candidate manifests (L4, #665;
//! plan v3 §7.3 steps 6-9, §7.4, §7.5). Provisional until E1 (#650).
//!
//! Three records, all canonical (#653) and kept in the archive:
//!
//! - A **candidate manifest** ([`write_manifest`]) names exactly what one
//!   composition used and produced: every retained input, the baseline, the
//!   profile, the recipe, the output subject and the actual mode, plus what
//!   is still undecided. A composition that produced no candidate gets the
//!   same record without a subject, so an attempt is never success-shaped.
//! - A **resolution request** ([`request_resolution`]) turns a conflict, or
//!   a candidate whose independent checks failed, into a bounded decision.
//!   Raising it is the authorization point: whatever preference it carries
//!   was given by whoever raised it.
//! - A **synthesized group** ([`resolve`]) records a resolver's accepted
//!   proposal and the new candidate it became.
//!
//! [`resolve`] takes only the request's record reference. It reads the
//! archived record, re-reads every contribution it names from the archive,
//! and recomputes the decision key, the scope and the protected paths;
//! nothing a caller holds in memory is trusted. It then enforces, in order:
//!
//! 1. the allowance: [`MAX_SYNTHESIS_ATTEMPTS`] per decision, charged before
//!    dispatch, shared by every request for the same decision or for a
//!    larger or smaller set of the same contributions;
//! 2. scope: writes outside the permitted paths, to protected policy,
//!    harness or toolchain paths under any spelling, that touch a symlink,
//!    or that make a file executable are `scope_violation`;
//! 3. no last writer: without an authorized preference, keeping one side of
//!    a conflict (compared after whitespace and line-ending normalization)
//!    is `unresolved`;
//! 4. nothing dropped: a proposal that removes a contribution's change from
//!    a path is `unresolved`, for conflicts and failed checks alike.
//!
//! Only then is the proposal materialized as a new candidate, produced by
//! [`Producer::Resolver`] and unverified like every candidate. Every failure,
//! including an error after dispatch, is recorded as one of `unresolved`,
//! `inconclusive`, `scope_violation`, `infrastructure_deferred` or
//! `budget_exhausted`.
//!
//! No resolver ships here: [`Resolver`] is the narrow interface a bounded
//! synthesizer implements, exercised by fakes in tests.
//!
//! See `docs/architecture/local-v3-l4-resolution.md`.

use crate::collaboration_archive::{self, ArchiveError, CommitOid, ObjectDigest, RetainedSnapshot};
use crate::collaboration_capture::OperationId;
use crate::collaboration_state::CollaborationStore;
use crate::composer::{
    self, COMPOSER_BASELINE_SOURCE, ComposeError, Composition, CompositionRequest, Entries, Entry,
};
use crate::composition::{
    Candidate, CandidateInput, CompositionMode, CompositionOutcome, Producer,
};
use aethyme_contracts::experimental_v0::canonical_json::{MAX_DOCUMENT_BYTES, Object, Value};
use aethyme_contracts::experimental_v0::{
    EntryKind, FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshotId,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rusqlite::{OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

mod allowance_ledger;
mod apply;
mod attempt_input;
mod attempt_marks;
mod attempt_types;
mod attempt_views;
mod baseline_config;
mod begin;
mod charging;
mod contents;
mod decision;
mod dispatch_limits;
mod dropped_changes;
mod errors;
mod finishing;
mod group_shape;
mod history;
mod input_manifest;
mod input_retention;
mod ledger_setup;
mod load;
mod load_bytes;
mod manifest;
mod manifest_decoding;
mod manifest_encoding;
mod outcomes;
mod paths;
mod protection;
mod raise_request;
mod records;
mod request_export;
mod request_identity;
mod request_parts;
mod request_scope;
mod request_state;
mod reservations;
mod resolve;
mod resolver;
mod response_decoding;
mod response_encoding;
mod response_envelope;
mod response_reader;
mod retained_result;
mod schemas;
mod settling;
mod status_row;
mod synthesized_result;
mod validation;

use allowance_ledger::LEDGER;
use allowance_ledger::comparable_attempts;
use allowance_ledger::decode_canonical_decision_set;
use allowance_ledger::join_set;
use apply::apply_response;
pub use attempt_input::read_attempt_input;
use attempt_input::verify_attempt_inputs;
pub use attempt_marks::mark_attempt_dispatching;
pub use attempt_marks::mark_attempt_unknown;
use attempt_marks::validate_attempt_binding;
pub use attempt_types::BeginResolutionAttempt;
use attempt_types::ExistingAttemptRow;
pub use attempt_types::InputManifestEntry;
pub use attempt_types::ResolutionAttemptStatus;
pub use attempt_types::ResolutionInputManifest;
pub(crate) use attempt_types::RetainedSynthesisProof;
pub use attempt_types::UnverifiedSynthesis;
pub use attempt_views::attempt_status;
pub(crate) use attempt_views::attempt_status_from_connection;
pub use attempt_views::exported_attempt_packet;
use baseline_config::baseline_config_toml;
use baseline_config::decode_baseline_config;
use baseline_config::parse_baseline_gates;
use baseline_config::validate_baseline_config_kind;
pub use begin::begin_attempt;
pub(crate) use charging::ManagedChargeContext;
use charging::charge;
use charging::charge_in_transaction_with_metadata;
pub(crate) use charging::charge_managed_in_transaction;
use contents::Contents;
use contents::keeps_one_side;
use decision::Decision;
pub use decision::ResolutionRequest;
pub use dispatch_limits::DispatchLimits;
pub(crate) use dispatch_limits::request_record_limit;
use dropped_changes::drops_a_change;
pub use errors::ResolutionError;
use errors::invalid;
pub use finishing::finish_bound_attempt;
use finishing::outcome_detail;
use group_shape::validate_synthesized_group_shape;
use history::accumulator_before;
use history::changed_paths;
use history::hex;
use history::retained_candidate;
use input_manifest::attempt_inputs;
pub(crate) use input_manifest::build_input_manifest;
use input_manifest::visible_input_snapshots;
use input_retention::load_attempt_manifest;
pub(crate) use input_retention::resolution_input_digest;
pub(crate) use input_retention::retain_attempt_inputs;
pub(crate) use ledger_setup::initialize_ledger_in_transaction;
use ledger_setup::now_ms;
use ledger_setup::settle;
pub use load::load_request;
pub(crate) use load::load_request_bounded;
use load::member_value;
use load::members_of;
use load_bytes::load_request_from_bytes;
pub use manifest::CandidateManifest;
pub use manifest::InputRef;
pub use manifest::write_manifest;
use manifest_decoding::decode_input_manifest;
use manifest_decoding::validate_manifest_scope;
use manifest_encoding::append_manifest_bytes;
use manifest_encoding::encode_input_manifest;
use manifest_encoding::entry_kind_name;
pub use outcomes::Resolution;
pub use outcomes::ResolutionAttemptState;
pub use outcomes::ResolutionOutcome;
pub use outcomes::SynthesizedCandidate;
use paths::fold_path;
use paths::normalize_path;
use protection::Protection;
#[cfg(test)]
use protection::security_patterns_from_config;
use raise_request::Parts;
use raise_request::assemble;
pub use raise_request::request_resolution;
use records::object;
pub use records::read_record;
use records::store_record;
use records::text;
pub use request_parts::Allowance;
pub use request_parts::ConflictPath;
pub use request_parts::FailedCheck;
pub use request_parts::GroupMember;
pub use request_parts::Preference;
pub use request_parts::RequirementRef;
pub use request_parts::Trigger;
use reservations::attempts_used;
use reservations::charge_in_transaction;
pub(crate) use reservations::has_unresolved_managed_comparable_in_transaction;
#[cfg(test)]
#[cfg(test)]
use reservations::managed_attempt_decision_matches;
use resolve::after_dispatch;
use resolve::failed;
pub use resolve::resolve;
pub use resolver::Proposal;
pub use resolver::ProposedFile;
pub use resolver::ResolutionFailure;
pub use resolver::ResolutionInputs;
pub use resolver::Resolver;
pub use resolver::ResolverIdentity;
pub use resolver::Response;
use response_decoding::ResponseReader;
use response_decoding::decode_response;
pub use response_decoding::decode_response_bytes;
use response_encoding::encode_response;
pub use response_encoding::encode_response_bytes;
pub use response_envelope::BoundResolutionResponse;
pub use response_envelope::decode_attempt_response_envelope;
pub(crate) use retained_result::read_retained_synthesized_result_for_refs;
pub(crate) use retained_result::read_synthesized_attempt_result_for_token_request;
use retained_result::verify_manifest_objects;
pub use schemas::CANDIDATE_MANIFEST_SCHEMA;
pub use schemas::RESOLUTION_REQUEST_SCHEMA;
pub use schemas::SYNTHESIZED_GROUP_SCHEMA;
use schemas::field;
pub use settling::resume_attempt_import;
use status_row::attempt_status_conn;
use status_row::parse_digest_hex;
use synthesized_result::historical_synthesis_trigger_is_valid;
pub use synthesized_result::read_synthesized_attempt_result;
pub(crate) use synthesized_result::read_synthesized_attempt_result_for_refs;
use validation::validate;

pub const CANDIDATE_MANIFEST_SCHEMA_NAME: &str = "aethyme.candidate-manifest/experimental-v0";

pub const RESOLUTION_REQUEST_SCHEMA_NAME: &str = "aethyme.resolution-request/experimental-v0";

pub const SYNTHESIZED_GROUP_SCHEMA_NAME: &str = "aethyme.synthesized-group/experimental-v0";

/// The producer profile of a candidate a resolver wrote.
pub const SYNTHESIS_PROFILE: &str = "aethyme.resolve.bounded/provisional-v0";

/// Automatic synthesis attempts per decision (plan §7.5's provisional
/// experiment; D15 sets the real caps before paid dispatch).
pub const MAX_SYNTHESIS_ATTEMPTS: u32 = 2;

/// Maximum encoded asynchronous response retained for one attempt.
const MAX_ASYNC_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

const ASYNC_ATTEMPT_SCHEMA_VERSION: i64 = 27;

const ASYNC_RESPONSE_MAGIC: &[u8] = b"aethyme-resolution-response\0\x01";

const ASYNC_INPUT_MANIFEST_MAGIC: &[u8] = b"aethyme-resolution-inputs\0\x01";

pub const ASYNC_RESPONSE_ENVELOPE_SCHEMA: &str =
    "aethyme.resolution-attempt-response/experimental-v0";

/// Directory names no resolver may write under, at any depth: the broker's
/// policy and gates, CI, Cargo configuration and tool configuration such as
/// `.config/nextest.toml` (whose `default-filter` can turn a test gate into
/// a no-op).
pub const PROTECTED_DIRECTORIES: &[&str] = &[".aethyme", ".github", ".cargo", ".config", ".git"];

/// File names no resolver may write, at any depth: Git settings that change
/// how content is read, the toolchain pin, build manifests and build
/// scripts.
pub const PROTECTED_FILES: &[&str] = &[
    ".gitattributes",
    ".gitmodules",
    "rust-toolchain",
    "rust-toolchain.toml",
    "cargo.toml",
    "cargo.lock",
    "build.rs",
];

/// The review rule requirement whose paths are protected too.
const SECURITY_REQUIREMENT: &str = "security";

/// Where a record is: its ID and the archive object holding its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRef {
    pub id: RecordId,
    pub object: ObjectDigest,
}

// ------------------------------------------------------------ validation

// --------------------------------------------------------------- manifests

// ----------------------------------------------------- resolution requests

// ----------------------------------------------------------------- paths

// ----------------------------------------------------------- the allowance

// ---------------------------------------------------------------- resolving

// ------------------------------------------------------------------ records

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_synthesis_trigger_requires_nonempty_checks_and_matching_candidate() {
        let accumulator = SourceSnapshotId::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
        let other_candidate =
            SourceSnapshotId::parse(&format!("sha256:{}", "1".repeat(64))).unwrap();
        let input = CommitOid::parse(&"a".repeat(40)).unwrap();
        let conflict = ConflictPath {
            path: "src/lib.rs".into(),
            input,
            reason: "content".into(),
        };
        assert!(historical_synthesis_trigger_is_valid(
            &Trigger::Conflict(vec![conflict]),
            &accumulator,
        ));
        assert!(!historical_synthesis_trigger_is_valid(
            &Trigger::Conflict(Vec::new()),
            &accumulator,
        ));
        assert!(historical_synthesis_trigger_is_valid(
            &Trigger::FailedChecks {
                candidate: accumulator.clone(),
                checks: vec![FailedCheck {
                    check: "native-gate:unit".into(),
                }],
            },
            &accumulator,
        ));
        assert!(!historical_synthesis_trigger_is_valid(
            &Trigger::FailedChecks {
                candidate: accumulator.clone(),
                checks: Vec::new(),
            },
            &accumulator,
        ));
        assert!(!historical_synthesis_trigger_is_valid(
            &Trigger::FailedChecks {
                candidate: other_candidate,
                checks: vec![FailedCheck {
                    check: "native-gate:unit".into(),
                }],
            },
            &accumulator,
        ));
    }

    #[test]
    fn dispatch_limits_stay_within_existing_local_io_caps() {
        let limits = DispatchLimits {
            max_manifest_bytes: collaboration_archive::MAX_METADATA_OBJECT_BYTES,
            max_manifest_entries: crate::execution_snapshot::MAX_FILES as u64,
            max_file_bytes: crate::execution_snapshot::MAX_FILE_BYTES,
            max_total_input_bytes: crate::execution_snapshot::MAX_INPUT_BYTES,
            max_response_bytes: MAX_ASYNC_RESPONSE_BYTES as u64,
        };
        assert_eq!(limits.validate().unwrap(), limits);
        assert_eq!(request_record_limit(limits).unwrap(), MAX_DOCUMENT_BYTES);

        assert!(
            DispatchLimits {
                max_manifest_bytes: collaboration_archive::MAX_METADATA_OBJECT_BYTES + 1,
                ..limits
            }
            .validate()
            .is_err()
        );
        assert!(
            DispatchLimits {
                max_manifest_entries: crate::execution_snapshot::MAX_FILES as u64 + 1,
                ..limits
            }
            .validate()
            .is_err()
        );
        assert!(
            DispatchLimits {
                max_file_bytes: crate::execution_snapshot::MAX_FILE_BYTES + 1,
                ..limits
            }
            .validate()
            .is_err()
        );
        assert!(
            DispatchLimits {
                max_total_input_bytes: crate::execution_snapshot::MAX_INPUT_BYTES + 1,
                ..limits
            }
            .validate()
            .is_err()
        );
        for max_response_bytes in [MAX_ASYNC_RESPONSE_BYTES as u64 + 1, u64::MAX] {
            assert!(
                DispatchLimits {
                    max_response_bytes,
                    ..limits
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn read_only_attempt_status_rejects_pre_v27_schema_typed() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
                 INSERT INTO meta(key,value) VALUES('schema_version','26');",
            )
            .unwrap();
        let error = attempt_status_from_connection(&connection, "attempt:test", "session:test")
            .unwrap_err();
        assert_eq!(error.code(), "unsupported_schema");
        assert!(matches!(
            &error,
            ResolutionError::UnsupportedSchema {
                required: 27,
                actual: 26
            }
        ));
    }

    fn protection() -> Protection {
        Protection {
            harness: [fold_path("pkg/check.sh"), fold_path("harness")]
                .into_iter()
                .collect(),
            gate_files: BTreeSet::new(),
            security_patterns: Vec::new(),
            security: None,
        }
    }

    #[test]
    fn protection_configuration_errors_are_not_downgraded_to_no_protection() {
        let ambiguous = baseline_config_toml("config", |path| {
            Ok(match path {
                ".aethyme/config.toml" => Some("[review.trigger]\nenabled = true\n".into()),
                ".aethyme/config.yaml" => Some("review: {}\n".into()),
                _ => None,
            })
        });
        assert!(matches!(ambiguous, Err(ResolutionError::InvalidRequest(_))));

        let malformed =
            baseline_config_toml("config", |path| {
                Ok((path == ".aethyme/config.toml")
                    .then(|| "[review.trigger\nenabled = true\n".into()))
            })
            .unwrap()
            .unwrap();
        assert!(security_patterns_from_config(&malformed).is_err());

        assert!(security_patterns_from_config("review = false").is_err());
        assert!(parse_baseline_gates("gate = [{ name = 7, command = 'cargo test' }]").is_err());
        assert!(decode_baseline_config(".aethyme/config.toml", vec![0xff]).is_err());
        assert!(validate_baseline_config_kind(".aethyme/config.toml", EntryKind::Symlink).is_err());
    }

    #[test]
    fn protected_paths_are_matched_under_any_spelling_and_depth() {
        let p = protection();
        for path in [
            ".aethyme/gates.toml",
            ".AETHYME/gates.toml",
            ".Aethyme./gates.toml",
            ".aethy\u{200c}me/gates.toml",
            "sub/.github/workflows/ci.yml",
            ".cargo/config.toml",
            "packages/x/.cargo/config.toml",
            "packages/aethyme/rust/.config/nextest.toml",
            "pkg/.gitattributes",
            "deep/sub/.GITMODULES",
            "rust-toolchain",
            "x/rust-toolchain.toml",
            "packages/aethyme/rust/Cargo.toml",
            "crates/x/build.rs",
            "Cargo.lock",
            "pkg/check.sh",
            "PKG/Check.sh",
            "harness/run.sh",
            ".aethyme",
        ] {
            assert!(p.reason(path).is_some(), "{path}");
        }
        for path in [
            "src/main.rs",
            "app.html",
            "aethyme/gates.toml",
            "pkg/check.sh.txt",
            "harnessed/x",
        ] {
            assert!(p.reason(path).is_none(), "{path}");
        }
    }

    #[test]
    fn requirement_paths_have_one_spelling() {
        for (path, normal) in [
            ("./pkg/check.sh", "pkg/check.sh"),
            ("/pkg/check.sh", "pkg/check.sh"),
            ("pkg//check.sh", "pkg/check.sh"),
            ("pkg/", "pkg"),
            ("pkg", "pkg"),
        ] {
            assert_eq!(normalize_path(path).unwrap(), normal, "{path}");
        }
        assert!(normalize_path("../x").is_err());
        assert!(normalize_path("/").is_err());
    }

    #[test]
    fn a_decision_shares_its_allowance_with_larger_and_smaller_sets() {
        let set = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let decision = Decision {
            kind: "failed_checks",
            members: set(&["a", "b"]),
            paths: BTreeSet::new(),
        };
        assert!(decision.comparable(&set(&["a", "b"]), &BTreeSet::new()));
        assert!(decision.comparable(&set(&["a"]), &BTreeSet::new()));
        assert!(decision.comparable(&set(&["a", "b", "u"]), &BTreeSet::new()));
        assert!(!decision.comparable(&set(&["a", "c"]), &BTreeSet::new()));
        let conflict = Decision {
            kind: "conflict",
            members: set(&["a", "b"]),
            paths: set(&["x"]),
        };
        assert!(!conflict.comparable(&set(&["a", "b"]), &set(&["y"])));
    }

    fn managed_decision_request(members: &[&str], paths: &[&str]) -> ResolutionRequest {
        let set = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        let baseline = RetainedSnapshot {
            snapshot_id: SourceSnapshotId::parse(&format!("sha256:{}", "0".repeat(64))).unwrap(),
            record_id: RecordId::parse(&format!("sha256:{}", "1".repeat(64))).unwrap(),
            commit: CommitOid::parse(&"a".repeat(40)).unwrap(),
            entry_count: 0,
            content_bytes: 0,
        };
        ResolutionRequest {
            record: None,
            decision: Decision {
                kind: "conflict",
                members: set(members),
                paths: set(paths),
            },
            decision_members: Vec::new(),
            members: Vec::new(),
            contents: Vec::new(),
            trigger: Trigger::Conflict(Vec::new()),
            baseline: baseline.clone(),
            accumulator: baseline,
            requirements: Vec::new(),
            scope: Vec::new(),
            protection: Protection {
                harness: BTreeSet::new(),
                gate_files: BTreeSet::new(),
                security_patterns: Vec::new(),
                security: None,
            },
            preference: None,
            allowance: Allowance { limit: 3, used: 0 },
        }
    }

    #[test]
    fn managed_decision_fields_match_canonical_ledger_identity() {
        let request = managed_decision_request(&["b", "a", "b"], &["src/z", "src/a"]);
        let (key, kind, members, paths) = request.managed_decision_fields();
        assert_eq!(key, request.decision_key());
        assert_eq!(kind, "conflict");
        assert_eq!(members, "a\nb");
        assert_eq!(paths, "src/a\nsrc/z");
        assert!(managed_attempt_decision_matches(
            &request, &key, kind, &members, &paths,
        ));
    }

    #[test]
    fn managed_attempt_rows_match_exact_bindings_and_hold_subset_or_superset_decisions() {
        let request = managed_decision_request(&["a", "b"], &["src/a", "src/b"]);
        let key = request.decision.key();
        assert!(managed_attempt_decision_matches(
            &request,
            &key,
            "conflict",
            "a\nb",
            "src/a\nsrc/b",
        ));
        assert!(!managed_attempt_decision_matches(
            &request,
            &key,
            "conflict",
            "b\na",
            "src/a\nsrc/b",
        ));

        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE resolution_attempts (
                    attempt_id INTEGER PRIMARY KEY,
                    decision_key TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    members TEXT NOT NULL,
                    paths TEXT NOT NULL,
                    resolver TEXT NOT NULL,
                    session_label TEXT,
                    outcome TEXT,
                    async_state TEXT
                );",
            )
            .unwrap();

        let set = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        for (members, paths) in [
            (vec!["a"], vec!["src/a"]),
            (vec!["a", "b", "c"], vec!["src/a", "src/b", "src/c"]),
        ] {
            let stored = Decision {
                kind: "conflict",
                members: set(&members),
                paths: set(&paths),
            };
            connection
                .execute(
                    "INSERT INTO resolution_attempts
                     (decision_key,kind,members,paths,resolver,session_label,outcome,async_state)
                     VALUES(?1,?2,?3,?4,'local-managed-resolution',NULL,NULL,'outcome_unknown')",
                    rusqlite::params![
                        stored.key(),
                        stored.kind,
                        join_set(&stored.members),
                        join_set(&stored.paths),
                    ],
                )
                .unwrap();
            assert!(
                has_unresolved_managed_comparable_in_transaction(&connection, &request).unwrap()
            );
            connection
                .execute("DELETE FROM resolution_attempts", [])
                .unwrap();
        }

        let unrelated = Decision {
            kind: "conflict",
            members: set(&["a", "b"]),
            paths: set(&["src/c"]),
        };
        connection
            .execute(
                "INSERT INTO resolution_attempts
                 (decision_key,kind,members,paths,resolver,session_label,outcome,async_state)
                 VALUES(?1,?2,?3,?4,'local-managed-resolution',NULL,NULL,'dispatching')",
                rusqlite::params![
                    unrelated.key(),
                    unrelated.kind,
                    join_set(&unrelated.members),
                    join_set(&unrelated.paths),
                ],
            )
            .unwrap();
        assert!(!has_unresolved_managed_comparable_in_transaction(&connection, &request).unwrap());
    }

    #[test]
    fn asynchronous_response_encoding_is_deterministic_and_round_trips() {
        let response = Response::Proposal(Proposal {
            writes: BTreeMap::from([
                (
                    "src/main.rs".into(),
                    Some(ProposedFile {
                        kind: EntryKind::Regular,
                        bytes: b"fn main() {}\n".to_vec(),
                    }),
                ),
                ("src/old.rs".into(), None),
            ]),
            brief: Some("combine both changes".into()),
        });
        let encoded = encode_response(&response, MAX_ASYNC_RESPONSE_BYTES).unwrap();
        let decoded = decode_response(&encoded).unwrap();
        assert_eq!(
            encode_response(&decoded, MAX_ASYNC_RESPONSE_BYTES).unwrap(),
            encoded
        );
        assert_eq!(
            ObjectDigest::of(&encoded),
            ObjectDigest::of(&encode_response(&decoded, MAX_ASYNC_RESPONSE_BYTES).unwrap())
        );
    }

    #[test]
    fn asynchronous_response_decoder_rejects_truncation_and_trailing_bytes() {
        let encoded = encode_response(
            &Response::Unresolved("no safe merge".into()),
            MAX_ASYNC_RESPONSE_BYTES,
        )
        .unwrap();
        assert!(decode_response(&encoded[..encoded.len() - 1]).is_err());
        let mut trailing = encoded;
        trailing.push(0);
        assert!(decode_response(&trailing).is_err());
    }
}
