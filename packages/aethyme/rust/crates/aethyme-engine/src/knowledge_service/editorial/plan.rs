use super::*;
use store::{Change, Entry, Snapshot};
pub(super) fn build(s: &Snapshot, prior: &Entry, edit: &mut Edit) -> Outcome<(String, Change)> {
    let id = &prior.node.id;
    let old = prior.resource.as_ref().ok_or("denied")?;
    let content = matches!(edit.action.as_str(), "propose" | "correct" | "amend");
    if content {
        if edit.body.trim().is_empty()
            || edit.body.len() > 4096
            || edit.rationale.trim().len() < 8
            || edit.rationale.len() > 512
            || edit
                .body
                .chars()
                .chain(edit.rationale.chars())
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err("invalid");
        }
    } else if !edit.body.is_empty() || !edit.rationale.is_empty() {
        return Err("invalid");
    }
    if matches!(edit.action.as_str(), "propose" | "correct") {
        return create(s, prior, edit);
    }
    let curated = reviewable(prior);
    if edit.proposal_id.is_some() || !(proposal(prior) || curated) {
        return Err("denied");
    }
    let rev = hash(&(id, &s.revision, &edit.action, &edit.body, &edit.rationale))?;
    let mut lifecycle = old.lifecycle.clone();
    lifecycle.editorial = match (&old.lifecycle.editorial, edit.action.as_str()) {
        (Editorial::Draft, "amend") if !curated => {
            if old.editions[0].body == edit.body && old.provenance.rationale == edit.rationale {
                return Err("unchanged");
            }
            let mut r = old.clone();
            r.revision = rev;
            r.editions[0].body = edit.body.clone();
            r.provenance.rationale = edit.rationale.clone();
            r.provenance.actor = Actor::Agent;
            return Ok((
                id.clone(),
                Change::Amend {
                    resource: Box::new(r),
                },
            ));
        }
        (Editorial::Draft, "submit") => Editorial::InReview,
        (Editorial::InReview, "return") => Editorial::Draft,
        (Editorial::InReview, "approve") if !curated => Editorial::Approved,
        (Editorial::InReview, "ratify") if curated => {
            lifecycle.authority = Authority::Normative;
            Editorial::Approved
        }
        (Editorial::Draft | Editorial::InReview, "withdraw") if !curated => Editorial::Withdrawn,
        _ => return Err("denied"),
    };
    Ok((
        id.clone(),
        Change::Transition {
            id: id.clone(),
            revision: rev,
            lifecycle,
        },
    ))
}

pub(super) fn proposal(e: &Entry) -> bool {
    e.node.kind == Kind::Document
        && e.node.source.is_none()
        && !e.node.partial
        && e.resource.as_ref().is_some_and(|r| {
            r.lifecycle.authority == Authority::Advisory
                && r.lifecycle.visibility == Visibility::Public
                && r.lifecycle.applicability == Applicability::Planned
                && r.lifecycle.implementation == Implementation::NotApplicable
                && r.editions.len() == 1
                && r.evidence.is_empty()
                && matches!(r.profiles.as_slice(), [Profile::Proposal(_)])
                && r.editions[0].edition == "proposal"
        })
}

fn hash<T: Serialize>(v: &T) -> Outcome<String> {
    Ok(blake3::hash(&serde_json::to_vec(v).map_err(|_| "invalid")?)
        .to_hex()
        .to_string())
}

fn create(s: &Snapshot, prior: &Entry, edit: &mut Edit) -> Outcome<(String, Change)> {
    let slug = if edit.action == "correct" {
        "correction"
    } else {
        "proposal"
    };
    let id = match &edit.proposal_id {
        Some(id)
            if domains::valid_id(Kind::Document, id)
                && id.split('_').nth(1) == Some(slug)
                && !s.entries.contains_key(id) =>
        {
            id.clone()
        }
        None if edit.confirm.is_none() => super::super::enrollment::allocate(
            Kind::Document,
            slug,
            &mut s.entries.keys().cloned().collect(),
        )?,
        _ => return Err("invalid"),
    };
    edit.proposal_id = Some(id.clone());
    let revision = hash(&(&s.revision, &id, &edit.body, &edit.rationale))?;
    let original = prior.resource.as_ref().ok_or("denied")?;
    let source = &original.editions[0];
    let r = Resource {
        id: id.clone(),
        revision: revision.clone(),
        lifecycle: Lifecycle {
            authority: Authority::Advisory,
            applicability: Applicability::Planned,
            implementation: Implementation::NotApplicable,
            editorial: Editorial::Draft,
            visibility: Visibility::Public,
        },
        provenance: Provenance {
            source: format!("knowledge/{}", prior.node.id),
            source_revision: original.revision.clone(),
            actor: Actor::Agent,
            rationale: edit.rationale.clone(),
            rejected_alternatives: vec![],
        },
        profiles: vec![Profile::Proposal(prior.node.id.clone())],
        editions: vec![Edition {
            title: format!(
                "{} · {}",
                if slug == "proposal" {
                    "Proposal"
                } else {
                    "Correction"
                },
                source.title.chars().take(120).collect::<String>()
            ),
            language: source.language.clone(),
            edition: "proposal".into(),
            body: edit.body.clone(),
        }],
        evidence: vec![],
    };
    let e = Entry {
        node: Node {
            id: id.clone(),
            kind: Kind::Document,
            layer: Layer::Intent,
            home: prior.node.home.clone(),
            partial: false,
            source: None,
            profile: Some(ProfileRef {
                id: id.clone(),
                revision,
            }),
        },
        resource: Some(r),
        governance: None,
        terms: None,
        links: [Edge {
            from: id.clone(),
            to: prior.node.id.clone(),
            relation: Relation::References,
            qualifier: None,
        }]
        .into(),
    };
    Ok((id, Change::Propose { entry: Box::new(e) }))
}
