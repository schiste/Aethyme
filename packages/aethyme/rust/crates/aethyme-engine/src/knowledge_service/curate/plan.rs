use super::*;

pub(super) fn build(
    root: &Path,
    snapshot: &store::Snapshot,
    choice: &mut Selection,
) -> Outcome<(Vec<store::Change>, Vec<Value>)> {
    if !(1..=16).contains(&choice.documents.len()) {
        return Err("invalid");
    }
    let mut used = snapshot.entries.keys().cloned().collect();
    let domain = identity(
        Kind::Domain,
        &choice.domain,
        &mut choice.domain_id,
        &mut used,
    )?;
    let mut changes = Vec::new();
    let governance = Domain {
        parent: None,
        policy: Policy {
            visibility: Visibility::Public,
            denied: BTreeSet::new(),
        },
    };
    if let Some(old) = snapshot.entries.get(&domain) {
        if old.governance.as_ref() != Some(&governance) {
            return Err("denied");
        }
    } else {
        changes.push(store::Change::Create {
            entry: Box::new(store::Entry {
                node: Node {
                    id: domain.clone(),
                    kind: Kind::Domain,
                    layer: Layer::Intent,
                    home: None,
                    source: None,
                    partial: false,
                    profile: None,
                },
                governance: Some(governance),
                resource: None,
                terms: None,
                links: BTreeSet::new(),
            }),
        });
    }
    let mut ids = BTreeMap::new();
    for doc in &mut choice.documents {
        let id = identity(Kind::Document, &doc.slug, &mut doc.id, &mut used)?;
        if ids.insert(doc.slug.clone(), id).is_some() {
            return Err("invalid");
        }
    }
    let head = source::head(root)?;
    let mut extracts = Vec::new();
    for doc in &choice.documents {
        let body = source::excerpt(root, &head, doc)?;
        let new = document(doc, &domain, &ids, body, &head)?;
        extracts.push(json!({"id":new.node.id,"source":new.node.source,"edition":new.resource.as_ref().unwrap().editions[0]}));
        if let Some(old) = snapshot.entries.get(&new.node.id) {
            let mut normalized = old.clone();
            if let (Some(r), Some(src), Some(profile)) = (
                &mut normalized.resource,
                &mut normalized.node.source,
                &mut normalized.node.profile,
            ) {
                src.revision = head.clone();
                r.provenance.source_revision = head.clone();
                r.revision = new.resource.as_ref().unwrap().revision.clone();
                profile.revision = r.revision.clone();
            }
            if normalized != new {
                changes.push(store::Change::RefreshDocument {
                    entry: Box::new(new),
                });
            }
        } else {
            changes.push(store::Change::Create {
                entry: Box::new(new),
            });
        }
    }
    if changes.is_empty() {
        return Err("unchanged");
    }
    Ok((changes, extracts))
}

fn identity(
    kind: Kind,
    slug: &str,
    id: &mut Option<String>,
    used: &mut BTreeSet<String>,
) -> Outcome<String> {
    if let Some(id) = id {
        if !domains::valid_id(kind, id) || id.split('_').nth(1) != Some(slug) {
            return Err("invalid");
        }
        used.insert(id.clone());
        return Ok(id.clone());
    }
    let fresh = super::super::enrollment::allocate(kind, slug, used)?;
    *id = Some(fresh.clone());
    Ok(fresh)
}

fn document(
    d: &Document,
    home: &str,
    ids: &BTreeMap<String, String>,
    body: String,
    head: &str,
) -> Outcome<store::Entry> {
    if d.title.trim().is_empty()
        || d.title.len() > 180
        || d.title.chars().any(char::is_control)
        || d.language.is_empty()
        || d.language.len() > 35
        || !d
            .language
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || d.references.len() > 12
        || d.references.contains(&d.slug)
    {
        return Err("invalid");
    }
    let id = ids[&d.slug].clone();
    let mut links = BTreeSet::new();
    for name in &d.references {
        links.insert(Edge {
            from: id.clone(),
            to: ids.get(name).ok_or("invalid")?.clone(),
            relation: Relation::References,
            qualifier: None,
        });
    }
    let revision =
        blake3::hash(&serde_json::to_vec(&(d, &body, head, &links)).map_err(|_| "invalid")?)
            .to_hex()
            .to_string();
    let resource = Resource {
        id: id.clone(),
        revision: revision.clone(),
        lifecycle: Lifecycle {
            editorial: Editorial::Draft,
            authority: Authority::Advisory,
            applicability: Applicability::Current,
            implementation: Implementation::NotApplicable,
            visibility: Visibility::Public,
        },
        provenance: Provenance {
            source: d.path.clone(),
            source_revision: head.into(),
            actor: Actor::Automation,
            rationale: "Selected public document excerpt".into(),
            rejected_alternatives: Vec::new(),
        },
        editions: vec![Edition {
            title: d.title.clone(),
            body,
            edition: "source".into(),
            language: d.language.clone(),
        }],
        profiles: Vec::new(),
        evidence: Vec::new(),
    };
    Ok(store::Entry {
        node: Node {
            id: id.clone(),
            kind: Kind::Document,
            layer: Layer::Intent,
            home: Some(home.into()),
            source: Some(SourceRange {
                path: d.path.clone(),
                revision: head.into(),
                start_line: d.first,
                end_line: d.last,
            }),
            partial: false,
            profile: Some(ProfileRef { id, revision }),
        },
        links,
        resource: Some(resource),
        terms: None,
        governance: None,
    })
}
