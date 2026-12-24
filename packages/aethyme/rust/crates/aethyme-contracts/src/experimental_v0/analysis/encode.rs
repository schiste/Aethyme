//! Writing the canonical analysis result record.

use super::*;

impl AnalysisEnvelope {
    /// The canonical record and its ID, for producers. Unknown dimensions are
    /// omitted, so they read back as unknown.
    ///
    /// A reader passing a result on forwards the original record bytes rather
    /// than re-encoding: re-encoding drops values it did not recognize, which a
    /// newer reader may understand.
    ///
    /// # Panics
    ///
    /// If the envelope breaks a rule [`AnalysisEnvelope::from_record`] checks
    /// (a result without an available outcome, a base subject on a
    /// non-comparison, …).
    pub fn to_record(&self) -> (Vec<u8>, RecordId) {
        let text = |s: &str| Value::String(s.to_string());
        let mut members = vec![
            ("schema".to_string(), text(ANALYSIS_RESULT_SCHEMA_NAME)),
            ("operation".to_string(), text(self.operation.as_str())),
            ("subject".to_string(), subject_value(&self.subject)),
            ("profile".to_string(), profile_value(&self.profile)),
            ("authority".to_string(), text(ADVISORY_AUTHORITY)),
        ];
        if let Some(base) = &self.base_subject {
            members.push(("base_subject".to_string(), subject_value(base)));
        }
        let states = [
            (
                "outcome",
                match self.outcome {
                    Outcome::Available => Some("available"),
                    Outcome::Unavailable => Some("unavailable"),
                    Outcome::Incompatible => Some("incompatible"),
                    Outcome::Unknown => None,
                },
            ),
            (
                "freshness",
                match self.freshness {
                    Freshness::Exact => Some("exact"),
                    Freshness::Stale => Some("stale"),
                    Freshness::Unknown => None,
                },
            ),
            (
                "coverage",
                match self.coverage {
                    Coverage::CompleteWithinProfile => Some("complete_within_profile"),
                    Coverage::Partial => Some("partial"),
                    Coverage::Unknown => None,
                },
            ),
            (
                "limits",
                match self.limits {
                    Limits::WithinLimits => Some("within_limits"),
                    Limits::Truncated => Some("truncated"),
                    Limits::Unknown => None,
                },
            ),
        ];
        for (name, value) in states {
            if let Some(value) = value {
                members.push((name.to_string(), text(value)));
            }
        }
        let optional = [
            ("reason", self.reason.as_deref().map(text)),
            (
                "heuristic_confidence",
                self.heuristic_confidence.as_deref().map(text),
            ),
            (
                "gaps",
                (!self.gaps.is_empty())
                    .then(|| Value::Array(self.gaps.iter().map(|gap| text(gap)).collect())),
            ),
            ("provenance", self.provenance.clone()),
            ("limit_detail", self.limit_detail.clone()),
            ("result", self.result.clone()),
        ];
        for (name, value) in optional {
            if let Some(value) = value {
                members.push((name.to_string(), value));
            }
        }
        let requires = ANALYSIS_RESULT_SCHEMA
            .required_capabilities(members.iter().map(|(name, _)| name.as_str()));
        if !requires.is_empty() {
            members.push((
                "requires".to_string(),
                Value::Array(requires.into_iter().map(text).collect()),
            ));
        }
        let bytes =
            Value::Object(Object::new(members).expect("distinct keys")).to_canonical_bytes();
        let decoded = Self::from_record(&bytes).expect("an envelope encodes to a valid record");
        debug_assert_eq!(decoded.status(), self.status());
        let id = Record::decode(&bytes, &[&ANALYSIS_RESULT_SCHEMA])
            .expect("checked above")
            .id();
        (bytes, id)
    }
}

fn subject_value(subject: &Subject) -> Value {
    let (kind, key, value) = match subject {
        Subject::Snapshot(id) => ("source_snapshot", "id", id.as_str()),
        Subject::LegacyGitRevision(revision) => {
            ("legacy_git_revision", "revision", revision.as_str())
        }
        Subject::ChangedPaths(digest) => ("changed_paths", "digest", digest.as_str()),
    };
    object(&[("kind", kind), (key, value)])
}

fn profile_value(profile: &ProfileRef) -> Value {
    match profile {
        ProfileRef::Pinned(id) => object(&[("kind", "pinned"), ("id", id.as_str())]),
        ProfileRef::Legacy(name) => object(&[("kind", "legacy"), ("name", name)]),
    }
}

pub(super) fn object(members: &[(&str, &str)]) -> Value {
    Value::Object(
        Object::new(
            members
                .iter()
                .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
                .collect(),
        )
        .expect("distinct keys"),
    )
}
