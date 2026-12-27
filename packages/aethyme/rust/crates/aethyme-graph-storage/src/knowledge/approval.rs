//! Marking wording the owner has approved: the one storage write transaction
//! allowed in a linked session worktree. `knowledge publish` also changes the
//! catalogue there, by writing it in an isolated copy and copying the files
//! back. Callers establish the approval before calling.
use super::*;
use aethyme_graph_schema::knowledge::profiles::Authority;

/// Digest of what the owner reads and approves. Source pins, revisions and the
/// review state are left out, so approval survives a move but not an edit.
pub fn wording(entry: &Entry) -> Result<String> {
    let mut entry = entry.clone();
    entry.node.profile = None;
    if let Some(source) = &mut entry.node.source {
        source.revision.clear();
        (source.start_line, source.end_line) = (0, 0);
    }
    if let Some(resource) = &mut entry.resource {
        resource.revision.clear();
        resource.provenance.source_revision.clear();
        resource.lifecycle.editorial = Editorial::Draft;
        resource.lifecycle.authority = Authority::Advisory;
    }
    Ok(codec::digest(&codec::line(&entry)?))
}

/// Mark records approved. Accepts only a linked session worktree or an isolated
/// checkout, never a broker-managed main checkout.
pub fn approve(root: &Path, expected_revision: &str, ids: &BTreeSet<String>) -> Result<Receipt> {
    let base = load(root)?;
    let mut context = policy::Context {
        subject: "written-approval".into(),
        now_ms: 1,
        ..Default::default()
    };
    context.human_authorities.insert("owner".into());
    let mut changes = Vec::new();
    for id in ids {
        let resource = base.entries.get(id).and_then(|e| e.resource.as_ref());
        let mut lifecycle = resource.ok_or("missing resource")?.lifecycle.clone();
        lifecycle.editorial = Editorial::Approved;
        lifecycle.authority = Authority::Normative;
        changes.push(Change::Transition {
            id: id.clone(),
            revision: codec::digest(format!("approve\n{expected_revision}\n{id}").as_bytes()),
            lifecycle,
        });
        context
            .approvals
            .insert((context.subject.clone(), id.clone(), "owner".into()));
    }
    let request = Request {
        expected_revision: expected_revision.into(),
        idempotency_key: format!("approve:{expected_revision}"),
        changes,
    };
    if !check_candidate(&base, &request, &context)?.passes() {
        return Err("blocked by policy".into());
    }
    disk::transaction_if(root, &request, false, false, session_worktree)
}

/// A linked worktree has a `.git` file. Everything else needs the isolated rule.
fn session_worktree(root: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(root.join(".git")).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    crate::ensure_isolated_graph_write(root)
}
