use super::*;

impl Snapshot {
    pub(super) fn apply(&mut self, change: &Change) -> Result<Option<String>> {
        let text = match change {
            Change::Create { entry } | Change::Propose { entry } => {
                let id = &entry.node.id;
                if self.entries.contains_key(id) {
                    return Err("duplicate identity".into());
                }
                let action = if matches!(change, Change::Propose { .. }) {
                    if !entry.resource.as_ref().is_some_and(|r| {
                        r.lifecycle.editorial == Editorial::Draft
                            && r.profiles.iter().any(|p| matches!(p, Profile::Proposal(_)))
                    }) {
                        return Err("proposal must be a draft proposal".into());
                    }
                    "propose"
                } else {
                    "create"
                };
                self.entries.insert(id.clone(), *entry.clone());
                format!("{action} {id} in {}", entry.domain()?)
            }
            Change::Link { edge } => {
                let record = self.entries.get_mut(&edge.from).ok_or("missing source")?;
                if !record.links.insert(edge.clone()) {
                    return Ok(None);
                }
                format!("link {} {:?} {}", edge.from, edge.relation, edge.to)
            }
            Change::RefreshDocument { entry } => {
                let id = &entry.node.id;
                let old = self.entries.get_mut(id).ok_or("missing document")?;
                refresh(old, entry)?;
                *old = *entry.clone();
                format!("refresh document {id}")
            }
            Change::Amend { resource } => {
                let entry = self
                    .entries
                    .get_mut(&resource.id)
                    .ok_or("missing resource")?;
                let old = entry.resource.as_ref().ok_or("missing profile")?;
                if old == resource.as_ref() {
                    return Ok(None);
                }
                if old.lifecycle != resource.lifecycle {
                    return Err("use transition for lifecycle changes".into());
                }
                let message = format!(
                    "amend {} {} -> {}",
                    resource.id, old.revision, resource.revision
                );
                entry.replace(*resource.clone())?;
                message
            }
            Change::Transition {
                id,
                revision,
                lifecycle,
            } => {
                let entry = self.entries.get_mut(id).ok_or("missing entry")?;
                let mut next = entry.resource.clone().ok_or("missing resource")?;
                if next.lifecycle == *lifecycle {
                    return Ok(None);
                }
                let message = format!("transition {id} {:?} -> {:?}", next.lifecycle, lifecycle);
                next.lifecycle = lifecycle.clone();
                next.revision = revision.clone();
                entry.replace(next)?;
                message
            }
        };
        Ok(Some(text))
    }
}

impl Entry {
    fn replace(&mut self, next: Resource) -> Result<()> {
        if self
            .resource
            .as_ref()
            .is_some_and(|r| r.revision == next.revision)
        {
            return Err("new revision required".into());
        }
        self.node.profile = Some(ProfileRef {
            id: next.id.clone(),
            revision: next.revision.clone(),
        });
        self.resource = Some(next);
        Ok(())
    }
}

fn refresh(old: &Entry, next: &Entry) -> Result<()> {
    use aethyme_graph_schema::knowledge::{
        Relation, Visibility,
        profiles::{Actor, Applicability, Authority, Implementation},
    };
    let curated = |e: &Entry| {
        matches!(
            e.node.kind,
            Kind::Document
                | Kind::Capability
                | Kind::Requirement
                | Kind::Component
                | Kind::Decision
                | Kind::Concept
        ) && e.terms.is_none()
            && !e.node.partial
            && e.links.iter().all(|l| {
                (l.relation == Relation::References
                    || (e.node.kind == Kind::Component && l.relation == Relation::Implements))
                    && l.qualifier.is_none()
            })
            && e.resource.as_ref().is_some_and(|r| {
                let p = &r.provenance;
                r.profiles.is_empty()
                    && r.evidence.is_empty()
                    && matches!(
                        (r.lifecycle.editorial, r.lifecycle.authority),
                        (Editorial::Draft, Authority::Advisory)
                            | (Editorial::Approved, Authority::Normative)
                    )
                    && r.lifecycle.visibility == Visibility::Public
                    && r.lifecycle.applicability == Applicability::Current
                    && r.lifecycle.implementation == Implementation::NotApplicable
                    && p.actor == Actor::Automation
                    && p.rationale == "Selected public document excerpt"
                    && e.node
                        .source
                        .as_ref()
                        .is_some_and(|s| s.path == p.source && s.revision == p.source_revision)
            })
    };
    // A refresh never approves. It can only carry approval of the same wording.
    let official = |e: &Entry| e.resource.as_ref().is_some_and(Resource::authoritative);
    if official(next) && !(official(old) && wording(old)? == wording(next)?) {
        return Err("changed wording needs approval".into());
    }
    if !curated(old)
        || !curated(next)
        || old.node.kind != next.node.kind
        || old.node.home != next.node.home
        || old.node.profile == next.node.profile
    {
        return Err("only a versioned public excerpt can be refreshed".into());
    }
    Ok(())
}
