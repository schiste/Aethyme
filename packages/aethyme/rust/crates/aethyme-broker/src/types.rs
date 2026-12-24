//! Typed rows and enums for the broker store.
//!
//! Enums are stored as stable lowercase TEXT. The `as_str`/`parse` pairs
//! are the single source of truth for those strings — they are part of the
//! on-disk contract, so variants may be added but never renamed.

use crate::error::BrokerError;

macro_rules! text_enum {
    ($name:ident, $field:literal, { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant,)+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }

            pub fn parse(value: &str) -> Result<Self, BrokerError> {
                match value {
                    $($text => Ok(Self::$variant),)+
                    other => Err(BrokerError::InvalidEnumValue {
                        field: $field,
                        value: other.to_string(),
                    }),
                }
            }
        }

        // JSON output uses exactly the on-disk strings, so the --json
        // contract and the storage contract can never drift apart.
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = <String as serde::Deserialize>::deserialize(d)?;
                Self::parse(&value).map_err(serde::de::Error::custom)
            }
        }
    };
}

mod advisory_enums;
mod advisory_rows;
mod gate_and_merge_enums;
mod gate_rows;
mod lease_rows;
mod merge_and_event_rows;
mod note_rows;
mod operation_enums;
mod operation_rows;
mod session_context;
mod session_enums;
mod session_rows;

pub use advisory_enums::AdvisoryAction;
pub use advisory_enums::AdvisoryAudience;
pub use advisory_enums::AdvisoryDeliverySurface;
pub use advisory_enums::AdvisoryProducer;
pub use advisory_enums::AdvisoryResolutionState;
pub use advisory_enums::AdvisorySeverity;
pub use advisory_enums::EntryExposureResolutionKind;
pub use advisory_enums::EntryExposureState;
pub use advisory_rows::Advisory;
pub use advisory_rows::AdvisoryDeliveryMetric;
pub use advisory_rows::AdvisoryDeliverySummary;
pub use advisory_rows::AdvisoryEvidence;
pub use advisory_rows::AdvisoryList;
pub use advisory_rows::EntryPathExposure;
pub use advisory_rows::NewAdvisory;
pub use gate_and_merge_enums::GateFailureClass;
pub use gate_and_merge_enums::GateStatus;
pub use gate_and_merge_enums::MergeStatus;
pub use gate_rows::GateCacheProvenance;
pub use gate_rows::GateDef;
pub use gate_rows::GateEnvironment;
pub use gate_rows::GateResult;
pub use gate_rows::NewGateResult;
pub use lease_rows::Lease;
pub use lease_rows::LeaseScope;
pub use merge_and_event_rows::Event;
pub use merge_and_event_rows::MERGE_QUEUE_HISTORY_SCHEMA_VERSION;
pub use merge_and_event_rows::MergeQueueEntry;
pub use merge_and_event_rows::MergeQueueHistoryPage;
pub use merge_and_event_rows::MergeQueueStatusCount;
pub use merge_and_event_rows::NewPrWatchState;
pub use merge_and_event_rows::NewSessionRepresentation;
pub use merge_and_event_rows::PrWatchState;
pub use merge_and_event_rows::RepresentationDiscovery;
pub use merge_and_event_rows::SessionRepresentation;
pub(crate) use merge_and_event_rows::VerificationCandidate;
pub use note_rows::AutomationNote;
pub use note_rows::AutomationNoteSend;
pub use note_rows::SessionNote;
pub use note_rows::SessionNoteList;
pub use operation_enums::OperationEffect;
pub use operation_enums::OperationIdentityProvenance;
pub use operation_enums::OperationProvider;
pub use operation_enums::OperationStatus;
pub use operation_rows::CoordinatedOperation;
pub use operation_rows::DEFAULT_OPERATION_HISTORY_LIMIT;
pub use operation_rows::MAX_OPERATION_HISTORY_LIMIT;
pub use operation_rows::NewCoordinatedOperation;
pub use operation_rows::OperationHistoryPage;
pub use operation_rows::OperationHistoryQuery;
pub use session_context::MAX_SESSION_SHORT_NAME_CHARS;
pub use session_context::NewSession;
pub use session_context::SessionContext;
pub use session_context::derive_session_short_name;
pub use session_context::validate_session_short_name;
pub use session_enums::LeaseKind;
pub use session_enums::ScopeKind;
pub use session_enums::ScopeOperation;
pub use session_enums::ScopeSource;
pub use session_enums::SessionCleanupState;
pub use session_enums::SessionOrigin;
pub use session_enums::SessionStatus;
pub use session_rows::Session;
pub use session_rows::SessionScope;
