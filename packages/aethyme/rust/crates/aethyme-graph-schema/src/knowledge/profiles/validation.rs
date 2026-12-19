use super::*;
use std::collections::BTreeSet;

#[derive(Default, Debug, Serialize)]
pub struct Coverage {
    pub resources: usize,
    pub with_profile: usize,
    pub with_source: usize,
    pub missing_required: usize,
    pub contradictions: usize,
}

impl Coverage {
    pub fn inspect<'a>(records: impl IntoIterator<Item = &'a Resource>) -> Self {
        let mut result = Self::default();
        for resource in records {
            result.resources += 1;
            result.with_profile += usize::from(!resource.profiles.is_empty());
            result.with_source += usize::from(
                !resource.provenance.source.trim().is_empty()
                    && !resource.provenance.source_revision.trim().is_empty(),
            );
            match resource.validate() {
                Err("missing required data") => result.missing_required += 1,
                Err(_) => result.contradictions += 1,
                Ok(()) => {}
            }
        }
        result
    }
}

impl Resource {
    pub fn validate(&self) -> Result<(), &'static str> {
        let blank = |s: &String| s.trim().is_empty();
        let p = &self.provenance;
        if [
            &self.id,
            &self.revision,
            &p.source,
            &p.source_revision,
            &p.rationale,
        ]
        .into_iter()
        .any(blank)
            || self.editions.is_empty()
            || p.rejected_alternatives.iter().any(blank)
            || self.editions.iter().any(|e| {
                [&e.language, &e.edition, &e.title, &e.body]
                    .into_iter()
                    .any(blank)
            })
            || self.evidence.iter().any(|e| {
                [
                    &e.evidence_id,
                    &e.resource_revision,
                    &e.implementation_revision,
                ]
                .into_iter()
                .any(blank)
            })
            || self.profiles.iter().any(|p| blank(p.value()))
        {
            return Err("missing required data");
        }
        let mut editions = BTreeSet::new();
        if self
            .editions
            .iter()
            .any(|e| !editions.insert((e.language.to_ascii_lowercase(), &e.edition)))
        {
            return Err("duplicate translation edition");
        }
        if self.lifecycle.authority == Authority::Normative
            && self.lifecycle.editorial != Editorial::Approved
        {
            return Err("normative intent requires approval");
        }
        if self
            .evidence
            .iter()
            .any(|e| e.visibility > self.lifecycle.visibility)
        {
            return Err("restricted evidence would leak through a wider record");
        }
        Ok(())
    }
}

impl Profile {
    fn value(&self) -> &String {
        match self {
            Self::Vision(v)
            | Self::Principle(v)
            | Self::Strategy(v)
            | Self::Goal(v)
            | Self::Metric(v)
            | Self::Persona(v)
            | Self::UserProblem(v)
            | Self::Research(v)
            | Self::Feature(v)
            | Self::AcceptanceScenario(v)
            | Self::Contract(v)
            | Self::Decision(v)
            | Self::Proposal(v)
            | Self::Milestone(v)
            | Self::Task(v)
            | Self::Lesson(v)
            | Self::Incident(v)
            | Self::Evaluation(v) => v,
        }
    }
}
