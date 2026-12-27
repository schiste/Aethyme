//! The metadata packet of an exchange.

use super::*;

/// Offers and announcements cannot decide a controller target or executor cwd.
/// The D10 variant keeps named fields in the public Rust API. Boxing its payload
/// would change that API; packet and enclosing event serialization are bounded
/// independently before bytes are retained.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Metadata {
    Contribution {
        contribution: String,
        source: String,
        availability: SourceAvailability,
        scope: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        brief: Option<String>,
    },
    /// Exact immutable revision objects plus explicit project and legacy
    /// capture bindings. These fields are untrusted claims until a local
    /// approved-project and FileId-history resolver verifies them.
    RevisionContribution {
        project_id: String,
        descriptor_record_id: String,
        descriptor_object_sha256: String,
        logical_contribution_id: String,
        capture_record_id: String,
        capture_receipt_record_id: String,
        revision_record_id: String,
        revision_object_sha256: String,
        revision_bytes_hex: BoundedHexPayload,
        #[serde(skip_serializing_if = "Option::is_none")]
        brief_record_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        brief_object_sha256: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        brief_bytes_hex: Option<String>,
        source: String,
        availability: SourceAvailability,
        scope: Vec<String>,
    },
    GenerationOffer {
        generation: String,
        prepared_receipt: String,
        source: String,
        pending_contributions: Vec<String>,
    },
}

impl Metadata {
    /// Build the advisory peer envelope around one canonical immutable
    /// revision. The descriptor references are claims only; staging and use
    /// still require a locally approved project binding and replayed FileIds.
    #[allow(clippy::too_many_arguments)]
    pub fn revision_contribution(
        project_id: &ProjectId,
        descriptor_record_id: &RecordId,
        descriptor_object_sha256: &str,
        capture_receipt_record_id: &RecordId,
        revision_bytes: &[u8],
        brief_bytes: Option<&[u8]>,
        availability: SourceAvailability,
        scope: Vec<String>,
    ) -> Result<Self, ExchangeError> {
        if revision_bytes.len() > MAX_REVISION_OBJECT_BYTES_IN_PACKET {
            return Err(ExchangeError::Limit);
        }
        let (revision, revision_record_id) = ContributionRevision::from_record(revision_bytes)
            .map_err(|_| invalid("revision record"))?;
        let brief_fields = match (revision.brief(), brief_bytes) {
            (None, None) => (None, None, None),
            (Some(reference), Some(bytes)) => {
                if bytes.len() > aethyme_contracts::experimental_v0::brief::MAX_BRIEF_RECORD_BYTES {
                    return Err(ExchangeError::Limit);
                }
                let (_, observed_id) =
                    Brief::from_record(bytes).map_err(|_| invalid("brief record"))?;
                if observed_id != reference.record_id
                    || crate::collaboration_archive::ObjectDigest::of(bytes).hex()
                        != reference.object_sha256
                {
                    return Err(invalid("brief object binding"));
                }
                (
                    Some(reference.record_id.to_string()),
                    Some(reference.object_sha256.clone()),
                    Some(lower_hex(bytes)),
                )
            }
            _ => return Err(invalid("incomplete brief object")),
        };
        let packet = Self::RevisionContribution {
            project_id: project_id.to_string(),
            descriptor_record_id: descriptor_record_id.to_string(),
            descriptor_object_sha256: descriptor_object_sha256.into(),
            logical_contribution_id: revision.contribution_id().to_string(),
            capture_record_id: revision.capture_record_id().to_string(),
            capture_receipt_record_id: capture_receipt_record_id.to_string(),
            revision_record_id: revision_record_id.to_string(),
            revision_object_sha256: crate::collaboration_archive::ObjectDigest::of(revision_bytes)
                .hex()
                .to_string(),
            revision_bytes_hex: BoundedHexPayload::from_bytes(revision_bytes)?,
            brief_record_id: brief_fields.0,
            brief_object_sha256: brief_fields.1,
            brief_bytes_hex: brief_fields.2,
            source: revision.result().to_string(),
            availability,
            scope,
        };
        packet.validate()?;
        Ok(packet)
    }

    pub(super) fn wire_limit(&self) -> usize {
        match self {
            Self::RevisionContribution { .. } => MAX_REVISION_PACKET_BYTES,
            Self::Contribution { .. } | Self::GenerationOffer { .. } => MAX_PACKET_BYTES,
        }
    }

    pub fn validate(&self) -> Result<(), ExchangeError> {
        match self {
            Self::Contribution {
                contribution,
                source,
                availability,
                scope,
                brief,
            } => {
                record_id(contribution)?;
                source_id(source)?;
                availability.validate()?;
                paths(scope)?;
                if brief.as_ref().is_some_and(|b| b.len() > 8192) {
                    return Err(ExchangeError::Limit);
                }
            }
            Self::RevisionContribution { .. } => self.validate_revision()?,
            Self::GenerationOffer {
                generation,
                prepared_receipt,
                source,
                pending_contributions,
            } => {
                record_id(generation)?;
                record_id(prepared_receipt)?;
                source_id(source)?;
                if pending_contributions.len() > 64 {
                    return Err(ExchangeError::Limit);
                }
                let mut seen = BTreeSet::new();
                for p in pending_contributions {
                    record_id(p)?;
                    if !seen.insert(p) {
                        return Err(invalid("duplicate pending contribution"));
                    }
                }
            }
        };
        Ok(())
    }

    pub fn record(&self) -> Result<Record, ExchangeError> {
        self.validate()?;
        canonical_with_limit(&PACKET, self, self.wire_limit())
    }
}
