//! Comparing a candidate with its envelope.

use super::*;

/// Compare an earlier and a freshly produced envelope against independently
/// reconstructed inputs. Passing is never permission to publish. In addition
/// to caller obligations above, snapshots must be duplicate-safe parsed. This
/// host must independently establish that any collection faithfully projects
/// the candidate and establish link observation provenance and freshness.
pub fn compare(
    previous: &[u8],
    fresh: &[u8],
    input: &Inputs<'_>,
) -> Result<ExperimentalMatch, &'static str> {
    if input.evaluator_identity.is_empty()
        || input.evaluator_identity.len() > 256
        || std::str::from_utf8(input.evaluator_identity).is_err()
        || input.expected_validator_name.is_empty()
        || input.expected_validator_version.is_empty()
    {
        return Err("invalid trusted evaluator identity");
    }
    let required: BTreeSet<_> = input.required_checks.iter().copied().collect();
    if required.is_empty() || required.len() != input.required_checks.len() || required.contains("")
    {
        return Err("nonempty distinct required checks needed");
    }
    let previous = envelope(previous)?;
    let fresh = envelope(fresh)?;
    let change = parse_change(input.change)?;
    let candidate = overlay(input.base, input.change, input.after)?;
    let policy = parse_unique(input.resolved_policy)?;
    let options = parse_unique(input.host_options)?;
    let plain_text_paragraphs = options["plain_text_paragraphs"]
        .as_bool()
        .ok_or("invalid host paragraph option")?;
    let collection = input
        .collection
        .map(|bytes| validate_collection(bytes, &candidate, &change))
        .transpose()?;
    let (sources, links) = match input.external_evidence {
        Some(bytes) => candidate_evidence(bytes, &change, input.host_options)?,
        None => (None, None),
    };
    let binding = candidate_binding(&CandidateArtifacts {
        change: input.change,
        resolved_policy: input.resolved_policy,
        host_options: input.host_options,
        evaluator: input.evaluator_identity,
        collection: input.collection,
        external_evidence: input.external_evidence,
        base_revision_sha256: snapshot_digest(input.base)?,
        candidate_revision_sha256: snapshot_digest(&candidate)?,
    })?;
    let binding_hex: String = binding.iter().map(|b| format!("{b:02x}")).collect();
    let entries = change["entries"]
        .as_array()
        .ok_or("invalid change entries")?;
    let by_id: BTreeMap<_, _> = candidate
        .items
        .iter()
        .map(|item| (item.entity_id.as_str(), item))
        .collect();
    let mut current = BTreeMap::new();
    let mut subject_entries = Vec::with_capacity(entries.len());
    for entry in entries {
        let id = entry["entity_id"].as_str().ok_or("invalid entity")?;
        let item = by_id.get(id).copied();
        let after = entry.get("after");
        let content = match (after, item) {
            (None, None) => None,
            (Some(_), Some(item)) => Some(item.source.as_bytes().to_vec()),
            _ => return Err("candidate subject differs"),
        };
        current.insert(id.to_owned(), content);
        subject_entries.push(json!({"entity_id": id, "sha256": after.map(|s| &s["sha256"])}));
    }
    let subject =
        json!({"change_id":change["change_id"], "base":change["base"], "entries":subject_entries});
    let decision = DecisionInputs {
        change: input.change.to_vec(),
        policy: input.resolved_policy.to_vec(),
        options: input.host_options.to_vec(),
        collection: input.collection.map(<[u8]>::to_vec),
        external: input.external_evidence.map(<[u8]>::to_vec),
        additional: BTreeMap::new(),
    };
    let mut coverage = None;
    let mut word_counts = BTreeMap::new();
    let mut character_counts = BTreeMap::new();
    let mut paragraph_counts = BTreeMap::new();
    for env in [&previous, &fresh] {
        if env["binding_sha256"] != binding_hex {
            return Err("candidate input binding differs");
        }
        let verdict = &env["verdict"];
        let observed = verdict
            .get("extensions")
            .and_then(|ext| ext.get("aexeo.observed-link-binding.v1"))
            .is_some();
        let source_bound = verdict
            .get("extensions")
            .and_then(|ext| ext.get("aexeo.change-evidence-input-binding.v1"))
            .is_some();
        if observed != links.is_some() || source_bound != sources.is_some() {
            return Err("external evidence does not match the verdict profile");
        }
        if verdict["subject"] != subject
            || verdict["validator"]["name"] != input.expected_validator_name
            || verdict["validator"]["version"] != input.expected_validator_version
        {
            return Err("verdict subject or validator differs");
        }
        let encoded = serde_json::to_vec(verdict).map_err(|_| "invalid verdict")?;
        strict_precheck_v1(
            &decision,
            &decision,
            &encoded,
            input.fresh_exit_code,
            input.fresh_timed_out,
            &current,
        )?;
        let checks: BTreeMap<_, _> = verdict["checks"]
            .as_array()
            .ok_or("invalid checks")?
            .iter()
            .filter_map(|c| c["id"].as_str().map(|id| (id, c)))
            .collect();
        let host_verified = portable_host_v2::verify(&policy, verdict, input.after, &checks)?;
        let mut coverage_change = change.clone();
        if host_verified {
            for entry in coverage_change["entries"]
                .as_array_mut()
                .ok_or("invalid entries")?
            {
                if entry["media_type"] == portable_host_v2::MEDIA {
                    entry["media_type"] = json!("text/plain");
                }
            }
        }
        coverage = Some(policy_coverage(
            &policy,
            &coverage_change,
            input.collection.is_some(),
            &checks,
        )?);
        if let Some(collection) = collection.as_ref() {
            verify_collection_statuses(&policy, collection, &checks)?;
        }
        verify_final_newline_statuses(&policy, &checks, input.after)?;
        verify_plain_word_count_statuses(&policy, &checks, input.after, &mut word_counts)?;
        verify_plain_paragraph_count_statuses(
            &policy,
            &checks,
            input.after,
            &mut paragraph_counts,
        )?;
        verify_plain_character_count_statuses(
            &policy,
            &checks,
            input.after,
            &mut character_counts,
        )?;
        evidence_capabilities_with_mode(
            &policy,
            &change,
            &checks,
            sources.as_ref(),
            links.as_ref(),
            plain_text_paragraphs,
        )?;
        for id in &required {
            if !checks
                .get(id)
                .is_some_and(|c| c["status"] == "passed" && c["blocking"] == true)
            {
                return Err("required check absent or not passing");
            }
        }
    }
    let mut old = previous["verdict"].clone();
    let mut new = fresh["verdict"].clone();
    old.as_object_mut()
        .ok_or("invalid verdict")?
        .remove("evaluated_at");
    new.as_object_mut()
        .ok_or("invalid verdict")?
        .remove("evaluated_at");
    if old != new {
        return Err("fresh verdict differs");
    }
    let (policy_gate_count, policy_check_count) = coverage.ok_or("missing policy coverage")?;
    Ok(ExperimentalMatch {
        policy_gate_count,
        policy_check_count,
    })
}
