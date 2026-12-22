use super::*;
use crate::knowledge::{Kind, Layer, Node, SourceRange};

#[test]
fn same_slug_and_merge_collisions() {
    let mut used = BTreeSet::new();
    let kind = Kind::Concept;
    let (a, _) = allocate(kind, "same-slug", &mut used, || Some([0; 10])).unwrap();
    let mut bytes = [[0; 10], [31; 10]].into_iter();
    let (b, retries) = allocate(kind, "same-slug", &mut used, || bytes.next()).unwrap();
    assert_eq!(retries, 1);
    assert_ne!(a, b);
    assert!(valid_id(kind, &b));
    assert!(!valid_id(Kind::Test, &b));
    assert!(!valid_id(kind, "concept_term_IIIIIIIIII"));
    assert_eq!(
        allocate(kind, "same-slug", &mut used, || Some([0; 10])),
        Err(Error::Collision)
    );
    let before = used.clone();
    assert_eq!(
        merge_created(
            &mut used,
            [(kind, "concept_new_0000000000".into()), (kind, a)]
        ),
        Err(Error::Collision)
    );
    assert_eq!(used, before);
}

#[test]
fn scoped_aliases_and_moves() {
    let mut t = Terms::default();
    t.rename("en".into(), "Old".into()).unwrap();
    t.rename("en".into(), "New".into()).unwrap();
    t.rename("fr".into(), "Nouveau".into()).unwrap();
    let mut other = Terms::default();
    other.aliases.insert("Old".into());
    let a = "concept_old_0123456789".to_string();
    let b = "concept_other_0123456789".to_string();
    let catalog = BTreeMap::from([(a.clone(), t), (b.clone(), other)]);
    let scope = BTreeSet::from([a.clone(), b.clone()]);
    assert_eq!(
        lookup(&catalog, &scope, "en", "Old"),
        Lookup::Ambiguous(scope.clone())
    );
    assert_eq!(lookup(&catalog, &scope, "fr", "New"), Lookup::Unresolved);
    assert_eq!(
        lookup(&catalog, &BTreeSet::from([a.clone()]), "fr", "Nouveau"),
        Lookup::Unique(a.clone())
    );
    let mut node = Node {
        id: a.clone(),
        kind: Kind::Concept,
        layer: Layer::Intent,
        home: Some("domain".into()),
        source: Some(SourceRange {
            path: "old".into(),
            revision: "one".into(),
            start_line: 1,
            end_line: 2,
        }),
        partial: false,
        profile: None,
    };
    let untouched = serde_json::to_vec(&catalog[&b]).unwrap();
    node.source.as_mut().unwrap().path = "moved".into();
    assert_eq!(node.id, a);
    assert_eq!(node.home.as_deref(), Some("domain"));
    assert_eq!(untouched, serde_json::to_vec(&catalog[&b]).unwrap());
}
