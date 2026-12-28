//! Loading the candidates' briefs and describing them to selection.

use super::*;

/// The candidates that could be read, their briefs by record, and every
/// contribution that could not.
pub(super) struct Material {
    pub(super) details: Vec<Detail>,
    pub(super) briefs: BTreeMap<String, (Brief, Value)>,
    pub(super) unreadable: Vec<String>,
    pub(super) brief_lost: bool,
}

/// Briefs are immutable objects named by their record; read them once.
/// One that cannot be read makes its contribution a gap.
pub(super) fn load_briefs(
    store: &CollaborationStore,
    details: Vec<Detail>,
    unreadable: &[String],
    stale_index: Vec<String>,
) -> Result<Material, ContextError> {
    let mut briefs: BTreeMap<String, (Brief, Value)> = BTreeMap::new();
    let mut unreadable = unreadable.to_vec();
    unreadable.extend(stale_index);
    let mut brief_lost = false;
    let mut kept = Vec::new();
    for detail in details {
        if let Some((id, sha)) = &detail.3
            && !briefs.contains_key(id)
        {
            match read_brief(store, sha)? {
                Some(read) => {
                    briefs.insert(id.clone(), read);
                }
                None => {
                    unreadable.push(detail.0.clone());
                    brief_lost = true;
                    continue;
                }
            }
        }
        kept.push(detail);
    }
    unreadable.sort();
    unreadable.dedup();
    Ok(Material {
        details: kept,
        briefs,
        unreadable,
        brief_lost,
    })
}

pub(super) fn candidates_for(material: &Material) -> Vec<Candidate> {
    material
        .details
        .iter()
        .map(|(id, changed, provenance, brief)| Candidate {
            id: id.clone(),
            seq: provenance.seq,
            changed: changed.clone(),
            brief: brief.as_ref().map(|(brief, _)| {
                let (brief, _) = &material.briefs[brief];
                CandidateBrief {
                    tokens: brief.token_count(),
                    scope_refs: brief
                        .decisions
                        .iter()
                        .map(|decision| decision.scope_ref.clone())
                        .collect(),
                }
            }),
            visible: true,
        })
        .collect()
}
