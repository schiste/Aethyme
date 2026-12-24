use super::*;

pub(super) fn build(
    root: &Path,
    snapshot: &store::Snapshot,
    choice: &mut Selection,
) -> Outcome<(Vec<store::Change>, Vec<Value>)> {
    let (most, action) = if choice.publishing {
        (limits::PUBLISH_DOCUMENTS, "Select fewer passages.")
    } else {
        let action = "`aethyme knowledge publish` takes a larger selection.";
        (limits::REQUEST_DOCUMENTS, action)
    };
    let count = choice.documents.len();
    if count == 0 {
        limits::note("The selection lists no documents.".to_owned());
        return Err("invalid");
    }
    limits::check("documents in the selection", count, most, action)?;
    let mut used = snapshot.entries.keys().cloned().collect();
    let domain = identity(
        Kind::Domain,
        &choice.domain,
        &mut choice.domain_id,
        &mut used,
    )?;
    let mut changes = Vec::new();
    let homes = hierarchy::prepare(snapshot, choice, domain, &mut used, &mut changes)?;
    let mut ids = BTreeMap::new();
    for doc in &mut choice.documents {
        let what = format!("bytes in slug `{}`", doc.slug);
        limits::check(what, doc.slug.len(), limits::SLUG_BYTES, "Shorten it.")?;
        let id = identity(hierarchy::kind(doc)?, &doc.slug, &mut doc.id, &mut used)?;
        if ids.insert(doc.slug.clone(), id).is_some() {
            return Err("invalid");
        }
    }
    let kinds = choice
        .documents
        .iter()
        .map(|d| (d.slug.as_str(), d.kind))
        .collect::<BTreeMap<_, _>>();
    for doc in &choice.documents {
        if !doc.implements.is_empty()
            && (doc.kind != Some(Kind::Component)
                || !doc.references.is_disjoint(&doc.implements)
                || doc.implements.iter().any(|name| {
                    !matches!(
                        kinds.get(name.as_str()),
                        Some(Some(Kind::Requirement | Kind::Capability))
                    )
                }))
        {
            return Err("invalid");
        }
    }
    let head = source::head(root)?;
    let mut extracts = Vec::new();
    let mut sources = BTreeMap::new();
    for doc in &choice.documents {
        let id = &ids[&doc.slug];
        if choice.held.contains(id) && snapshot.entries.contains_key(id) {
            continue;
        }
        let domain = homes
            .get(doc.home.as_ref().unwrap_or(&choice.domain))
            .ok_or("invalid")?;
        let body = source::excerpt(root, &head, doc, &mut sources)?;
        let mut new = document(doc, domain, &ids, body, &head)?;
        extracts.push(json!({"id":new.node.id,"source":new.node.source,"edition":new.resource.as_ref().unwrap().editions[0]}));
        if let Some(old) = snapshot.entries.get(&new.node.id) {
            keep_approval(old, &mut new);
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

/// Approval covers wording, so it follows a passage that only moved.
fn keep_approval(old: &store::Entry, new: &mut store::Entry) {
    if let Some(resource) = old.resource.as_ref().filter(|r| r.authoritative())
        && store::wording(old).is_ok_and(|before| store::wording(new) == Ok(before))
        && let Some(next) = &mut new.resource
    {
        next.lifecycle = resource.lifecycle.clone();
    }
}

pub(super) fn identity(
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
    let links = d.references.len() + d.implements.len();
    for (what, actual, allowed) in [
        ("title bytes", d.title.len(), limits::TITLE_BYTES),
        (
            "language tag bytes",
            d.language.len(),
            limits::LANGUAGE_BYTES,
        ),
        ("references and implements", links, limits::LINKS),
    ] {
        let what = format!("{what} of `{}`", d.slug);
        limits::check(what, actual, allowed, "Shorten it.")?;
    }
    if d.title.trim().is_empty()
        || d.title.chars().any(char::is_control)
        || d.language.is_empty()
        || !d
            .language
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || d.references.contains(&d.slug)
    {
        return Err("invalid");
    }
    let id = ids[&d.slug].clone();
    let mut links = BTreeSet::new();
    for name in d.references.iter().chain(&d.implements) {
        links.insert(Edge {
            from: id.clone(),
            to: ids.get(name).ok_or("invalid")?.clone(),
            relation: if d.implements.contains(name) {
                Relation::Implements
            } else {
                Relation::References
            },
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
            kind: hierarchy::kind(d)?,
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
