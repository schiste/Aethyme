//! Which change each editorial action may build, checked on records in memory.
use super::super::plan::{build, proposal};
use super::super::*;
use crate::knowledge_service::test_support::{record, snapshot};
use store::Change;

fn edit(action: &str, body: &str, rationale: &str) -> Edit {
    Edit {
        action: action.into(),
        body: body.into(),
        rationale: rationale.into(),
        proposal_id: None,
        confirm: None,
    }
}

const WHY: &str = "Explains the rotation";

#[test]
fn content_actions_need_bounded_text_and_others_take_none() {
    let subject = record("guide", "Guide", "Old body");
    let snap = snapshot(vec![subject.clone()]);
    for (case, mut change) in [
        ("blank body", edit("propose", " ", WHY)),
        ("long body", edit("propose", &"x".repeat(4097), WHY)),
        ("short rationale", edit("correct", "New", "because")),
        ("long rationale", edit("correct", "New", &"r".repeat(513))),
        ("control body", edit("amend", "bell\u{7}", WHY)),
        ("body on submit", edit("submit", "New", "")),
        ("rationale on return", edit("return", "", WHY)),
    ] {
        let got = build(&snap, &subject, &mut change);
        assert_eq!(got.err(), Some("invalid"), "{case}");
    }
    let mut unknown = edit("publish", "", "");
    assert_eq!(build(&snap, &subject, &mut unknown).err(), Some("denied"));
}

#[test]
fn a_new_proposal_is_a_linked_draft_and_keeps_its_previewed_id() {
    let subject = record("guide", &"T".repeat(200), "Old body");
    let snap = snapshot(vec![subject.clone()]);
    for (action, slug, label) in [
        ("propose", "proposal", "Proposal"),
        ("correct", "correction", "Correction"),
    ] {
        let mut first = edit(action, "New\tbody\n", WHY);
        let (id, change) = build(&snap, &subject, &mut first).unwrap();
        assert_eq!(first.proposal_id.as_deref(), Some(id.as_str()));
        assert_eq!(id.split('_').nth(1), Some(slug));
        let Change::Propose { entry } = change else {
            panic!("expected a proposal");
        };
        assert!(proposal(&entry));
        assert_eq!(entry.node.home.as_deref(), Some("home"));
        let resource = entry.resource.as_ref().unwrap();
        assert_eq!(resource.editions[0].body, "New\tbody\n");
        assert_eq!(
            resource.editions[0].title,
            format!("{label} · {}", "T".repeat(120))
        );
        assert_eq!(resource.provenance.source, "knowledge/guide");
        assert_eq!(resource.provenance.rationale, WHY);
        let edge = entry.links.iter().next().unwrap();
        assert_eq!(
            (edge.to.as_str(), edge.from.as_str()),
            ("guide", id.as_str())
        );

        // The confirmation replays the previewed ID and gets the same change.
        let mut replay = edit(action, "New\tbody\n", WHY);
        replay.proposal_id = Some(id.clone());
        replay.confirm = Some("candidate".into());
        assert_eq!(build(&snap, &subject, &mut replay).unwrap().0, id);
        let mut without_id = edit(action, "New\tbody\n", WHY);
        without_id.confirm = Some("candidate".into());
        assert_eq!(
            build(&snap, &subject, &mut without_id).err(),
            Some("invalid")
        );
        let mut foreign = edit(action, "New\tbody\n", WHY);
        foreign.proposal_id = Some("guide".into());
        assert_eq!(build(&snap, &subject, &mut foreign).err(), Some("invalid"));
    }
}

#[test]
fn lifecycle_moves_depend_on_whether_the_record_is_a_proposal_or_curated() {
    let curated = record("guide", "Guide", "Old body");
    let snap = snapshot(vec![curated.clone()]);
    let (_, change) = build(&snap, &curated, &mut edit("propose", "New", WHY)).unwrap();
    let Change::Propose { entry } = change else {
        panic!("expected a proposal");
    };
    let draft = *entry;
    let in_review = |mut entry: store::Entry| {
        entry.resource.as_mut().unwrap().lifecycle.editorial = Editorial::InReview;
        entry
    };
    let next = |prior: &store::Entry, action: &str| {
        build(&snap, prior, &mut edit(action, "", "")).map(|(_, change)| match change {
            Change::Transition { lifecycle, .. } => (lifecycle.editorial, lifecycle.authority),
            _ => panic!("expected a transition"),
        })
    };
    use Authority::{Advisory, Normative};
    let reviewed = in_review(draft.clone());
    let ruled = in_review(curated.clone());
    for (prior, action, expected) in [
        (&draft, "submit", Ok((Editorial::InReview, Advisory))),
        (&draft, "withdraw", Ok((Editorial::Withdrawn, Advisory))),
        (&draft, "approve", Err("denied")),
        (&reviewed, "approve", Ok((Editorial::Approved, Advisory))),
        (&reviewed, "return", Ok((Editorial::Draft, Advisory))),
        (&reviewed, "ratify", Err("denied")),
        (&curated, "submit", Ok((Editorial::InReview, Advisory))),
        (&curated, "withdraw", Err("denied")),
        (&ruled, "ratify", Ok((Editorial::Approved, Normative))),
        (&ruled, "approve", Err("denied")),
        (&ruled, "withdraw", Err("denied")),
    ] {
        assert_eq!(next(prior, action), expected, "{action}");
    }

    let amend = |body: &str, why: &str| build(&snap, &draft, &mut edit("amend", body, why));
    assert_eq!(amend("New", WHY).err(), Some("unchanged"));
    let (_, change) = amend("Newer", WHY).unwrap();
    let Change::Amend { resource } = change else {
        panic!("expected an amendment");
    };
    assert_eq!(resource.editions[0].body, "Newer");
    assert_ne!(resource.revision, draft.resource.as_ref().unwrap().revision);
    // A curated record is changed only by proposing against it.
    let mut direct = edit("amend", "Newer", WHY);
    assert_eq!(build(&snap, &curated, &mut direct).err(), Some("denied"));
    let mut named = edit("submit", "", "");
    named.proposal_id = Some("guide".into());
    assert_eq!(build(&snap, &draft, &mut named).err(), Some("denied"));
}

#[test]
fn pending_lists_sixteen_and_says_where_to_resume() {
    let curated = record("guide", "Guide", "Old body");
    let base = snapshot(vec![curated.clone()]);
    let mut records = vec![curated.clone()];
    for n in 0..18 {
        let (_, change) = build(&base, &curated, &mut edit("propose", "New", WHY)).unwrap();
        let Change::Propose { entry } = change else {
            panic!("expected a proposal");
        };
        let mut entry = *entry;
        entry.node.id = format!("p{n:02}");
        entry.resource.as_mut().unwrap().editions[0].title = "é".repeat(200);
        records.push(entry);
    }
    let mut withdrawn = records[18].clone();
    withdrawn.node.id = "p99".into();
    withdrawn.resource.as_mut().unwrap().lifecycle.editorial = Editorial::Withdrawn;
    records.push(withdrawn);
    let snap = snapshot(records);
    let visible = snap.entries.keys().cloned().collect();
    let page = wire::pending(&snap, &visible, "");
    let rows = page["result"]["pending"].as_array().unwrap();
    assert_eq!((rows.len(), &page["result"]["omitted"]), (16, &json!(2)));
    assert_eq!(rows[0]["title"], "é".repeat(160));
    assert_eq!(page["result"]["after"], "p15");
    let rest = wire::pending(&snap, &visible, "p15");
    assert_eq!(rest["result"]["pending"].as_array().unwrap().len(), 2);
    assert!(rest["result"]["after"].is_null());
}

#[test]
fn storage_refusals_map_to_retryable_statuses() {
    for (message, status) in [
        ("revision mismatch", "stale"),
        ("publication race detected", "stale"),
        ("writer busy or unsupported directory lock", "unavailable"),
        ("duplicate identity", "invalid"),
    ] {
        assert_eq!(wire::map(message.into()), status);
    }
}

#[test]
fn inspect_offers_only_the_actions_the_record_allows() {
    use crate::knowledge_service::test_support::{record, snapshot};
    use aethyme_graph_schema::knowledge::{
        Kind,
        profiles::{Applicability, Editorial, Profile},
    };
    let entry = |id: &str, editorial: Editorial, proposal: bool| {
        let mut entry = record(id, "Title", "body");
        let resource = entry.resource.as_mut().unwrap();
        resource.lifecycle.editorial = editorial;
        if proposal {
            entry.node.kind = Kind::Document;
            entry.node.source = None;
            resource.lifecycle.applicability = Applicability::Planned;
            resource.profiles = vec![Profile::Proposal("x".into())];
            resource.editions[0].edition = "proposal".into();
        }
        entry
    };
    let mut snap = snapshot(vec![
        entry("draft", Editorial::Draft, false),
        entry("review", Editorial::InReview, false),
        entry("idea", Editorial::Draft, true),
        entry("asked", Editorial::InReview, true),
        entry("done", Editorial::Approved, true),
    ]);
    let ask = |snap: &store::Snapshot, id: &str, action: &str| {
        let edit = serde_json::from_value(json!({"action":action})).unwrap();
        super::super::execute(Path::new("/missing"), snap, id, edit)
    };
    for (id, actions) in [
        ("draft", json!(["propose", "correct", "submit"])),
        ("review", json!(["propose", "correct", "ratify", "return"])),
        (
            "idea",
            json!(["propose", "correct", "amend", "submit", "withdraw"]),
        ),
        (
            "asked",
            json!(["propose", "correct", "approve", "return", "withdraw"]),
        ),
        ("done", json!(["propose", "correct"])),
    ] {
        let reply = ask(&snap, id, "inspect").unwrap();
        assert_eq!(reply["result"]["actions"], actions, "{id}");
        assert_eq!(reply["result"]["publication_authorized"], false);
    }
    // A record whose source cannot be confirmed is not submitted or ratified.
    assert_eq!(ask(&snap, "draft", "submit"), Err("stale"));
    assert_eq!(ask(&snap, "absent", "inspect"), Err("denied"));
    assert_eq!(ask(&snap, "home", "inspect"), Err("denied"));

    type Break = fn(&mut store::Entry);
    let cases: [(Break, &str); 5] = [
        (|e| e.node.partial = true, "denied"),
        (
            |e| {
                let editions = &mut e.resource.as_mut().unwrap().editions;
                let extra = editions[0].clone();
                editions.push(extra);
            },
            "denied",
        ),
        (
            |e| e.resource.as_mut().unwrap().editions[0].body = "x".repeat(8193),
            "invalid",
        ),
        (
            |e| e.resource.as_mut().unwrap().editions[0].title = "x".repeat(513),
            "invalid",
        ),
        (
            |e| e.resource.as_mut().unwrap().provenance.rationale = "x".repeat(2049),
            "invalid",
        ),
    ];
    for (broken, expected) in cases {
        let original = snap.entries["draft"].clone();
        broken(snap.entries.get_mut("draft").unwrap());
        assert_eq!(ask(&snap, "draft", "inspect"), Err(expected));
        snap.entries.insert("draft".into(), original);
    }
}

#[test]
fn a_confirmed_edit_that_policy_blocks_writes_nothing() {
    use crate::knowledge_service::test_support::*;
    use std::collections::BTreeSet;
    if !isolated(
        concat!(
            module_path!(),
            "::a_confirmed_edit_that_policy_blocks_writes_nothing"
        ),
        ALL,
    ) {
        return;
    }
    let (_dir, root, ids) = catalogue();
    add_partial_record(&root, &ids[1]);
    let snap = store::load(&root).unwrap();
    let edit = |fields: Value| serde_json::from_value::<Edit>(fields).unwrap();
    let files = catalogue_files(&root);

    // The candidate a confirmation would name, built as the edit builds it, so
    // that only the policy refusal stands between it and the write.
    let mut submit = edit(json!({"action":"submit"}));
    let (_, change) =
        super::super::plan::build(&snap, &snap.entries[&ids[0]], &mut submit).unwrap();
    let digest = blake3::hash(&serde_json::to_vec(&(&snap.revision, &change)).unwrap());
    let request = store::Request {
        expected_revision: snap.revision.clone(),
        idempotency_key: format!("edit:{digest}"),
        changes: vec![change],
    };
    let candidate = store::mutate(&root, &request, true).unwrap().revision;
    assert_ne!(candidate, snap.revision);
    let report = store::check_candidate(
        &snap,
        &request,
        &store::policy::Context {
            subject: candidate.clone(),
            now_ms: 1,
            human_authorities: BTreeSet::new(),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!report.passes());

    for fields in [
        json!({"action":"submit"}),
        json!({"action":"submit","confirm":candidate}),
        json!({"action":"correct","body":"Better guidance","rationale":"Clarifies the rule"}),
    ] {
        let refused = super::super::execute(&root, &snap, &ids[0], edit(fields.clone()));
        assert_eq!(refused, Err("blocked"), "{fields}");
        assert_eq!(catalogue_files(&root), files, "{fields}");
    }
    assert_eq!(store::load(&root).unwrap().revision, snap.revision);
}
