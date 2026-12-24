//! Provisional finite Local candidate waves (#667). Capture notifications only
//! admit already-authorized inputs. Composition runs the real provisional
//! composer; verification and acceptance remain unavailable until their
//! trusted adapters exist. No candidate code or publication is executed here.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_gc::archive_use;
use crate::collaboration_state::CollaborationStore;
use crate::composer::{self, Composition, CompositionBudget, CompositionRequest};
use crate::composition::{
    Candidate, CandidateInput, CompositionMode, CompositionOutcome, Producer,
};
use crate::local_target::{self as target, ControllerOwner, Phase, TargetError};
use crate::resolution::{self, FailedCheck, RequirementRef};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshotId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

mod admission;
mod binding_records;
mod completions;
mod compose;
mod compose_run;
mod conflict_payloads;
mod conflict_write;
mod control;
mod currency;
mod current_request;
mod error;
mod keys;
mod model;
pub(crate) mod prior_completion;
mod provenance;
mod queries;
mod recompose;
mod resolution_requests;
mod retention;
mod schema;
mod source_decode;
mod source_payloads;
mod source_validate;
mod source_write;
mod synthesis_attach;
mod synthesis_prefix;
mod synthesis_result;
mod synthesis_seed;
#[cfg(test)]
mod tests;

pub use admission::admit;
pub(crate) use admission::admit_after_notices;
use binding_records::validate_conflict_request_binding_records;
pub(crate) use completions::accepted_completion;
#[cfg(test)]
pub(crate) use completions::latest_completion_for;
pub use compose::compose;
pub(crate) use compose_run::compose_with_source;
pub(crate) use conflict_payloads::ConflictEnginePayload;
pub(crate) use conflict_payloads::ConflictOrderPayload;
pub(crate) use conflict_payloads::ConflictPayload;
pub(crate) use conflict_payloads::ConflictPlanPayload;
use conflict_payloads::ConflictSourcePayload;
use conflict_payloads::CurrentBlockedWaveProjection;
pub(crate) use conflict_payloads::CurrentConflictRequestBinding;
use conflict_write::conflict_record_ref;
use conflict_write::write_conflict_plan_record;
use conflict_write::write_conflict_source_record;
#[cfg(test)]
use control::commit_stop;
pub use control::observe_target;
pub use control::recover_dispatch;
pub use control::stop;
use currency::current;
use currency::guard_current;
pub use currency::require_current_resolution_request;
pub(crate) use current_request::current_conflict_request_binding;
pub(crate) use current_request::read_retained_conflict_request_binding;
use current_request::require_current_resolution_request_under_guards;
pub use error::WaveError;
use keys::id;
use keys::object;
use keys::record_ref;
use keys::snapshot;
pub use model::Admission;
pub use model::Run;
pub use model::Wave;
pub use model::WavePhase;
pub use model::WavePolicy;
pub use model::WaveSpec;
use provenance::SYNTHESIZED_GROUP_PROVENANCE_SCHEMA;
pub use provenance::SynthesizedGroupInput;
pub use provenance::SynthesizedGroupProvenance;
#[cfg(test)]
pub(crate) use queries::available;
pub(crate) use queries::available_under_owner_tick;
pub use queries::load;
pub use queries::tick;
pub use recompose::recompose_synthesized_conflict;
#[cfg(test)]
use resolution_requests::attach_resolution_request;
pub(crate) use resolution_requests::load_composition_source;
pub(crate) use resolution_requests::raise_resolution_for_failed_checks;
#[cfg(test)]
use resolution_requests::retain_resolution_request;
use retention::ConflictRequestRetentionInput;
use retention::RetentionGuards;
use retention::prepare_conflict_request_retention;
use retention::retain_composition_source;
use retention::validate_composition_source_roots;
use schema::ACCEPTED_BASELINE_TEXT_PROFILE;
use schema::COMPOSITION_SOURCE_MAX_BYTES;
use schema::COMPOSITION_SOURCE_SCHEMA;
use schema::COMPOSITION_SOURCE_SCHEMA_NAME;
use schema::CONFLICT_PLAN_SCHEMA;
use schema::CONFLICT_PLAN_SCHEMA_NAME;
use schema::CONFLICT_SOURCE_MAX_BYTES;
use schema::CONFLICT_SOURCE_SCHEMA;
use schema::CONFLICT_SOURCE_SCHEMA_NAME;
use schema::SCHEMA;
use schema::SCHEMA_NAME;
use source_decode::expected_composition_request;
use source_decode::request_from_payload;
use source_decode::source_from_payload;
pub(crate) use source_payloads::BudgetUsagePayload;
use source_payloads::CandidateInputPayload;
use source_payloads::CandidatePayload;
pub(crate) use source_payloads::ComposedWave;
pub(crate) use source_payloads::CompositionBudgetPayload;
use source_payloads::CompositionPayload;
pub(crate) use source_payloads::CompositionRequestPayload;
pub(crate) use source_payloads::CompositionSource;
use source_payloads::CompositionSourcePayload;
pub(crate) use source_payloads::ContributionPayload;
use source_payloads::RecordRefPayload;
pub(crate) use source_payloads::RequirementPayload;
#[cfg(test)]
use source_validate::prior_completion_recipe_matches;
use source_validate::requirement_payloads;
use source_validate::validate_source_context;
use source_write::ensure_resolution_supported;
#[cfg(test)]
use source_write::recipe_has_accepted_baseline;
use source_write::source_payload;
use source_write::write_source_record;
pub use synthesis_attach::attach_synthesized_attempt_result;
use synthesis_prefix::validate_seeded_synthesis_prefix;
pub(crate) use synthesis_prefix::validate_synthesized_group_roots;
pub(crate) use synthesis_result::read_synthesized_wave_result;
use synthesis_seed::conflict_group_member_matches;
use synthesis_seed::recipe_json_for_wave;
use synthesis_seed::seeded_conflict_binding_for_wave;
use synthesis_seed::seeded_recipe_record_ref;

#[cfg(test)]
struct SynthesizedAttachGuardCallback(Box<dyn FnMut(&CollaborationStore)>);

#[cfg(test)]
thread_local! {
    static SYNTHESIZED_ATTACH_GUARD_PROBE:
        RefCell<Option<SynthesizedAttachGuardCallback>> = const { RefCell::new(None) };
}

#[cfg(test)]
impl SynthesizedAttachGuardCallback {
    fn call(&mut self, store: &CollaborationStore) {
        (self.0)(store);
    }
}

#[cfg(test)]
pub(crate) struct SynthesizedAttachGuardProbe;

#[cfg(test)]
impl Drop for SynthesizedAttachGuardProbe {
    fn drop(&mut self) {
        SYNTHESIZED_ATTACH_GUARD_PROBE.with(|probe| {
            probe.borrow_mut().take();
        });
    }
}

#[cfg(test)]
pub(crate) fn observe_synthesized_attach_guards(
    callback: impl FnMut(&CollaborationStore) + 'static,
) -> SynthesizedAttachGuardProbe {
    SYNTHESIZED_ATTACH_GUARD_PROBE.with(|probe| {
        assert!(
            probe
                .borrow_mut()
                .replace(SynthesizedAttachGuardCallback(Box::new(callback)))
                .is_none()
        );
    });
    SynthesizedAttachGuardProbe
}

#[cfg(test)]
fn check_synthesized_attach_guards(store: &CollaborationStore) {
    SYNTHESIZED_ATTACH_GUARD_PROBE.with(|probe| {
        if let Some(callback) = probe.borrow_mut().as_mut() {
            callback.call(store);
        }
    });
}
