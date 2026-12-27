//! Validating the revision carried by a packet.

use super::*;

impl Metadata {
    pub(super) fn validate_revision(&self) -> Result<(), ExchangeError> {
        let Self::RevisionContribution {
            project_id,
            descriptor_record_id,
            descriptor_object_sha256,
            logical_contribution_id,
            capture_record_id,
            capture_receipt_record_id,
            revision_record_id,
            revision_object_sha256,
            revision_bytes_hex,
            brief_record_id,
            brief_object_sha256,
            brief_bytes_hex,
            source,
            availability,
            scope,
        } = self
        else {
            return Err(invalid("revision packet shape"));
        };
        let brief_record_id = brief_record_id.as_deref();
        let brief_object_sha256 = brief_object_sha256.as_deref();
        let brief_bytes_hex = brief_bytes_hex.as_deref();
        ProjectId::parse(project_id).map_err(|_| invalid("revision project identity"))?;
        record_id(descriptor_record_id)?;
        digest_text(descriptor_object_sha256)?;
        ContributionId::parse(logical_contribution_id)
            .map_err(|_| invalid("logical contribution identity"))?;
        record_id(capture_record_id)?;
        record_id(capture_receipt_record_id)?;
        record_id(revision_record_id)?;
        digest_text(revision_object_sha256)?;
        source_id(source)?;
        availability.validate()?;
        revision_paths(scope)?;

        // Preflight both object payloads before allocating either decoded byte
        // buffer. The enclosing Record length is measured separately below.
        let revision_hex_len = revision_bytes_hex.encoded_hex_len()?;
        let brief_hex_len = brief_bytes_hex.map_or(Ok(0), |encoded| {
            if encoded.len() > 2 * aethyme_contracts::experimental_v0::brief::MAX_BRIEF_RECORD_BYTES
            {
                return Err(ExchangeError::Limit);
            }
            validate_hex_chunk(encoded)?;
            Ok(encoded.len())
        })?;
        if revision_hex_len
            .checked_add(brief_hex_len)
            .is_none_or(|total| total > MAX_REVISION_PACKET_BYTES)
        {
            return Err(ExchangeError::Limit);
        }
        let revision_bytes = revision_bytes_hex.decode(MAX_REVISION_OBJECT_BYTES_IN_PACKET)?;
        if crate::collaboration_archive::ObjectDigest::of(&revision_bytes).hex()
            != revision_object_sha256.as_str()
        {
            return Err(invalid("revision object digest"));
        }
        let (revision, parsed_id) = ContributionRevision::from_record(&revision_bytes)
            .map_err(|_| invalid("revision record"))?;
        if parsed_id.as_str() != revision_record_id
            || revision.project_id().as_str() != project_id
            || revision.contribution_id().as_str() != logical_contribution_id
            || revision.capture_record_id().as_str() != capture_record_id
            || revision.result().as_str() != source
        {
            return Err(invalid("revision binding"));
        }

        match (
            revision.brief(),
            brief_record_id,
            brief_object_sha256,
            brief_bytes_hex,
        ) {
            (None, None, None, None) => {}
            (Some(reference), Some(id), Some(digest), Some(encoded)) => {
                record_id(id)?;
                digest_text(digest)?;
                validate_hex_chunk(encoded)?;
                let brief_bytes = decode_lower_hex(
                    encoded,
                    aethyme_contracts::experimental_v0::brief::MAX_BRIEF_RECORD_BYTES,
                )?;
                if id != reference.record_id.as_str()
                    || digest != reference.object_sha256
                    || crate::collaboration_archive::ObjectDigest::of(&brief_bytes).hex() != digest
                {
                    return Err(invalid("brief object binding"));
                }
                let (brief, brief_id) =
                    Brief::from_record(&brief_bytes).map_err(|_| invalid("brief record"))?;
                let (canonical, canonical_id) = brief.to_record();
                if brief_id.as_str() != id || canonical_id != brief_id || canonical != brief_bytes {
                    return Err(invalid("brief canonical record"));
                }
            }
            _ => return Err(invalid("incomplete brief object")),
        }
        Ok(())
    }
}
