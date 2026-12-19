//! An operator grant to edit drafts is not an authenticated K5 human approval.
use super::*;
use aethyme_graph_schema::knowledge::{
    Relation,
    profiles::{Authority, Editorial, Profile},
};
use store::Change;

pub(super) fn allowed(snapshot: &store::Snapshot, change: &Change) -> bool {
    let draft = |id: &str| {
        snapshot.entries.get(id)?.resource.as_ref().filter(|r| {
            r.lifecycle.authority == Authority::Advisory
                && r.lifecycle.editorial == Editorial::Draft
                && !r.profiles.iter().any(|p| {
                    matches!(
                        p,
                        Profile::Strategy(_) | Profile::Vision(_) | Profile::Principle(_)
                    )
                })
        })
    };
    match change {
        Change::Propose { entry } => {
            entry.links.is_empty()
                && entry.resource.as_ref().is_some_and(|r| {
                    r.lifecycle.authority == Authority::Advisory
                        && r.profiles.iter().all(|p| matches!(p, Profile::Proposal(_)))
                })
        }
        Change::Link { edge } => {
            matches!(edge.relation, Relation::References | Relation::Related)
                && draft(&edge.from).is_some()
                && draft(&edge.to).is_some()
        }
        Change::Transition { id, lifecycle, .. } => draft(id).is_some_and(|r| {
            let mut next = r.lifecycle.clone();
            next.editorial = Editorial::InReview;
            &next == lifecycle
        }),
        _ => false,
    }
}
