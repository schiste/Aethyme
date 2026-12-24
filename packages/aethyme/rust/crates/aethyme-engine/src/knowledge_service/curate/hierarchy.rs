use super::*;

// Only source-backed intent is curated here. A document cannot assert a passing test.
pub(super) fn kind(doc: &Document) -> Outcome<Kind> {
    match doc.kind.unwrap_or(Kind::Document) {
        k @ (Kind::Document
        | Kind::Concept
        | Kind::Capability
        | Kind::Decision
        | Kind::Component
        | Kind::Requirement) => Ok(k),
        _ => Err("invalid"),
    }
}

pub(super) fn prepare(
    snapshot: &store::Snapshot,
    choice: &mut Selection,
    root: String,
    used: &mut BTreeSet<String>,
    changes: &mut Vec<store::Change>,
) -> Outcome<BTreeMap<String, String>> {
    let action = "Group the documents under fewer subdomains.";
    let count = choice.subdomains.len();
    limits::check(
        "subdomains in the selection",
        count,
        limits::SUBDOMAINS,
        action,
    )?;
    ensure(snapshot, &root, None, changes)?;
    let mut homes = BTreeMap::from([(choice.domain.clone(), root.clone())]);
    for child in &mut choice.subdomains {
        let id = plan::identity(Kind::Domain, &child.slug, &mut child.id, used)?;
        if homes.insert(child.slug.clone(), id).is_some() {
            return Err("invalid");
        }
    }
    for child in &choice.subdomains {
        let parent = homes
            .get(child.parent.as_ref().unwrap_or(&choice.domain))
            .ok_or("invalid")?;
        ensure(snapshot, &homes[&child.slug], Some(parent.clone()), changes)?;
    }
    // Snapshot validation rejects cycles before preview or publication.
    Ok(homes)
}

fn ensure(
    snapshot: &store::Snapshot,
    domain: &str,
    parent: Option<String>,
    changes: &mut Vec<store::Change>,
) -> Outcome<()> {
    let governance = Domain {
        parent,
        policy: Policy {
            visibility: Visibility::Public,
            denied: BTreeSet::new(),
        },
    };
    if let Some(old) = snapshot.entries.get(domain) {
        if old.governance.as_ref() != Some(&governance) {
            return Err("denied");
        }
    } else {
        changes.push(store::Change::Create {
            entry: Box::new(store::Entry {
                node: Node {
                    id: domain.to_owned(),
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
    Ok(())
}
