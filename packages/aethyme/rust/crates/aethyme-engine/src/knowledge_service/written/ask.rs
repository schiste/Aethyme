use super::ledger::{Question, Status, now_ms, read, update};
use super::*;

/// Number the requested records and return the exact question to show.
pub(super) fn ask(root: &Path, common: &Path, ids: &[String]) -> Outcome<Value> {
    let snapshot = store::load(root).map_err(|_| "unavailable")?;
    let mut reader = curate::passages::Reader::new(root);
    let mut wanted = Vec::new();
    for id in ids.iter().collect::<BTreeSet<_>>() {
        let entry = snapshot.entries.get(id).ok_or("invalid")?;
        if !editorial::reviewable(entry) {
            return Err("denied");
        }
        if reader.matches(entry) != Some(true) {
            return Err("stale");
        }
        wanted.push((entry, store::wording(entry).map_err(|_| "invalid")?));
    }
    let numbered = update(common, |ledger| {
        Ok(wanted
            .into_iter()
            .map(|(entry, wording)| {
                let known = ledger
                    .questions
                    .iter()
                    .find(|(_, q)| q.wording == wording)
                    .map(|(n, q)| (*n, q.status));
                let (number, status) = known.unwrap_or_else(|| {
                    let next = ledger.questions.last_key_value().map_or(1, |(n, _)| n + 1);
                    let question = Question {
                        record: entry.node.id.clone(),
                        wording,
                        status: Status::Waiting,
                        changed_ms: now_ms(),
                    };
                    ledger.questions.insert(next, question);
                    (next, Status::Waiting)
                });
                (number, status, entry)
            })
            .collect::<Vec<_>>())
    })?;
    let rows = numbered
        .iter()
        .map(|(number, status, entry)| json!({"number":number,"id":entry.node.id,"status":status}))
        .collect::<Vec<_>>();
    let waiting = numbered
        .iter()
        .filter(|(_, status, _)| *status == Status::Waiting)
        .map(|(number, _, entry)| (*number, *entry))
        .collect::<Vec<_>>();
    Ok(
        json!({"schema_version":1,"ok":true,"status":"ok","revision":snapshot.revision,
        "result":{"questions":rows,"message":message(&waiting),
        "next":"Show message to the user word for word. Then, marked as your own view, recommend approve or reject for each number with one short reason. Only the user may run the answer command. Keep working if they do not answer."}}),
    )
}

fn message(waiting: &[(u64, &store::Entry)]) -> Option<String> {
    let numbers = waiting
        .iter()
        .map(|(n, _)| n.to_string())
        .collect::<Vec<_>>();
    let first = numbers.first()?;
    let mut text = String::from("Aethyme asks: do you approve this wording as an official rule?\n");
    for (number, entry) in waiting {
        let resource = entry.resource.as_ref()?;
        let edition = resource.editions.first()?;
        let quoted = edition.body.replace('\n', "\n> ");
        text.push_str(&format!(
            "\n**{number}. {}** ({})\n\n> {quoted}\n",
            edition.title, resource.provenance.source
        ));
    }
    // A trial that is not the `aethyme` on PATH says how to reach it.
    let program = std::env::var("AETHYME_KNOWLEDGE_COMMAND").unwrap_or_else(|_| "aethyme".into());
    text.push_str(&format!(
        "\nTo answer, enter one of these lines here, with the numbers you choose:\n\n```\n! {program} knowledge approve {}\n! {program} knowledge reject {first}\n```\n\nNo answer leaves it as a draft.",
        numbers.join(" ")
    ));
    Some(text)
}

/// Rules from the changed files that were never put to the owner, three at most.
pub fn due(root: &Path, common: &Path, changed: &[String]) -> Option<Vec<String>> {
    let snapshot = store::load(root).ok()?;
    let ledger = read(common).ok()?;
    let asked = ledger
        .questions
        .values()
        .map(|q| q.wording.as_str())
        .collect::<BTreeSet<_>>();
    let changed = changed.iter().collect::<BTreeSet<_>>();
    let mut reader = curate::passages::Reader::new(root);
    let ids = snapshot
        .entries
        .values()
        .filter(|e| {
            e.node
                .source
                .as_ref()
                .is_some_and(|s| changed.contains(&s.path))
                && editorial::reviewable(e)
                && store::wording(e).is_ok_and(|w| !asked.contains(w.as_str()))
                && reader.matches(e) == Some(true)
        })
        .take(3)
        .map(|e| e.node.id.clone())
        .collect();
    Some(ids)
}
