//! Public proposals are distinct records. The host chooses the repository and approval authority.
use super::*;
use aethyme_graph_schema::knowledge::{
    Edge, Kind, Layer, Node, ProfileRef, Relation, Visibility, domains, profiles::*,
};
use serde::Serialize;
use std::io::Read;
mod approval;
mod plan;
mod wire;
pub(super) use wire::{command, schema};

#[derive(Deserialize, Serialize, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Edit {
    action: String,
    body: String,
    rationale: String,
    proposal_id: Option<String>,
    confirm: Option<String>,
}

pub(super) fn enabled(root: &Path) -> bool {
    std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() == Ok("1")
        && std::env::var("AETHYME_KNOWLEDGE_K4").as_deref() == Ok("1")
        && std::env::var_os("AETHYME_KNOWLEDGE_EDITOR_ROOT").is_some_and(|p| {
            Path::new(&p).is_absolute() && root.canonicalize().is_ok_and(|r| r == Path::new(&p))
        })
}

pub(super) fn dispatch(root: &Path, r: Request, write: bool) -> Value {
    let _span = crate::phase_spans::span("knowledge_editorial");
    if !write || !enabled(root) || !super::enrollment::isolated(root) {
        return error("denied");
    }
    if r.mutation.is_some() || r.target.is_some() || r.cursor != 0 || r.request.len() > 256 {
        return error("invalid");
    }
    let Some(edit) = r.edit else {
        return error("invalid");
    };
    let Ok(snap) = store::load(root) else {
        return error("unavailable");
    };
    if r.revision != snap.revision {
        return error("stale");
    }
    let visible = crate::explore::knowledge::public_ids(&snap);
    if edit.action == "pending"
        && edit.confirm.is_none()
        && edit.body.is_empty()
        && edit.rationale.is_empty()
        && edit.proposal_id.is_none()
    {
        return wire::pending(&snap, &visible, &r.request);
    }
    if !visible.contains(&r.request) {
        return error("denied");
    }
    execute(root, &snap, &r.request, edit).unwrap_or_else(error)
}

type Outcome<T> = Result<T, &'static str>;

fn execute(root: &Path, snap: &store::Snapshot, subject: &str, mut edit: Edit) -> Outcome<Value> {
    let prior = snap.entries.get(subject).ok_or("denied")?;
    let resource = prior.resource.as_ref().ok_or("denied")?;
    if prior.node.partial || resource.editions.len() != 1 {
        return Err("denied");
    }
    let source = &resource.editions[0];
    if source.body.len() > 8192
        || source.title.len() > 512
        || resource.provenance.rationale.len() > 2048
    {
        return Err("invalid");
    }
    if edit.action == "inspect"
        && edit.confirm.is_none()
        && edit.proposal_id.is_none()
        && edit.body.is_empty()
        && edit.rationale.is_empty()
    {
        let proposal = plan::proposal(prior);
        let mut actions = vec!["propose", "correct"];
        if reviewable(prior) {
            match resource.lifecycle.editorial {
                Editorial::Draft => actions.push("submit"),
                Editorial::InReview => actions.extend(["ratify", "return"]),
                _ => {}
            }
        }
        if proposal {
            match resource.lifecycle.editorial {
                Editorial::Draft => actions.extend(["amend", "submit", "withdraw"]),
                Editorial::InReview => actions.extend(["approve", "return", "withdraw"]),
                _ => {}
            }
        }
        return Ok(
            json!({"ok":true,"schema_version":1,"status":"ok","revision":snap.revision,"result":{"id":subject,"body":source.body,"rationale":resource.provenance.rationale,"actions":actions,"editorial":resource.lifecycle.editorial,"publication_authorized":false}}),
        );
    }
    if reviewable(prior)
        && matches!(edit.action.as_str(), "submit" | "ratify")
        && super::curate::passages::Reader::new(root).matches(prior) != Some(true)
    {
        return Err("stale");
    }
    let (id, change) = plan::build(snap, prior, &mut edit)?;
    let digest =
        blake3::hash(&serde_json::to_vec(&(&snap.revision, &change)).map_err(|_| "invalid")?);
    let req = store::Request {
        expected_revision: snap.revision.clone(),
        idempotency_key: format!("edit:{digest}"),
        changes: vec![change],
    };
    let preview = store::mutate(root, &req, true).map_err(wire::map)?;
    let candidate = &preview.revision;
    let commit = edit.confirm.is_some();
    if commit && edit.confirm.as_ref() != Some(candidate) {
        return Err("stale");
    }
    let statement = approval::statement(root, &snap.revision, candidate, &id)?;
    let mut context = store::policy::Context {
        subject: candidate.clone(),
        now_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "unavailable")?
            .as_millis() as i64,
        ..Default::default()
    };
    let approval = matches!(edit.action.as_str(), "approve" | "ratify");
    if approval && commit {
        approval::authorize(root, &statement, &id, &mut context)?;
    }
    let report = store::check_candidate(snap, &req, &context).map_err(wire::map)?;
    let approval_preview = approval && !commit && report.review_required.contains(&id);
    if !report.passes() && !approval_preview {
        return Err("blocked");
    }
    let revision = if commit {
        store::mutate(root, &req, false)
            .map_err(wire::map)?
            .revision
    } else {
        snap.revision.clone()
    };
    let action = edit.action.clone();
    edit.confirm = Some(candidate.clone());
    let after = if edit.body.is_empty() {
        &source.body
    } else {
        &edit.body
    };

    let mut result = json!({"id":id,"action":action,"before":source.body,"after":after,"title":source.title,
       "rationale":if edit.rationale.is_empty(){&resource.provenance.rationale}else{&edit.rationale},
       "candidate_revision":candidate,"preview":!commit,"base_revision":snap.revision,"diff":preview.diff,
       "requires_signature":approval,"publication_authorized":false});
    if !commit {
        result["confirmation"] = json!({"schema_version":1,"operation":"editorial","revision":snap.revision,"request":subject,"edit":edit});
        if approval {
            result["statement"] = json!(statement);
        }
    }
    Ok(json!({"ok":true,"schema_version":1,"status":"ok","revision":revision,"result":result}))
}
pub(super) fn reviewable(e: &store::Entry) -> bool {
    matches!(e.node.kind, Kind::Requirement | Kind::Decision)
        && super::curate::passages::eligible(e)
}

#[cfg(test)]
mod tests;
