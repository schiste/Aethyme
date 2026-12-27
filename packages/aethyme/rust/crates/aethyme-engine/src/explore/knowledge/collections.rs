//! Root grants belong to the embedding host. Never deserialize a grant from tool input.
use super::*;
use aethyme_graph_schema::knowledge::Visibility;
use sha2::{Digest, Sha256};

pub enum Source<'a> {
    Public(&'a Path),
    Companion(&'a Path, Visibility),
    Local(&'a Path, Visibility),
    Ephemeral(&'a Snapshot, Visibility),
}
pub struct Grant<'a> {
    pub namespace: &'a str,
    pub revision: &'a str,
    pub source: Source<'a>,
}

/// Only one authorized namespace is searched. Revocation means dropping the
/// grant. Reopen for every read to avoid serving stale visibility decisions.
pub fn resolve(grants: &[Grant<'_>], qualified: &str, limit: usize) -> Result<Value, &'static str> {
    if std::env::var("AETHYME_KNOWLEDGE_K6").as_deref() != Ok("1")
        || std::env::var("AETHYME_KNOWLEDGE_K4").as_deref() != Ok("1")
    {
        return Err("unavailable");
    }
    let _span = span("knowledge_collection");
    let (namespace, term) = qualified.split_once("::").ok_or("invalid")?;
    if namespace.is_empty()
        || term.trim().is_empty()
        || term.len() > 2048
        || !(1..=16).contains(&limit)
    {
        return Err("invalid");
    }
    let mut matching = grants.iter().filter(|g| g.namespace == namespace);
    let Some(grant) = matching.next() else {
        return Err("unavailable");
    };
    if matching.next().is_some() {
        return Err("unavailable");
    }
    let stored;
    let (snapshot, clearance) = match grant.source {
        Source::Public(root) => {
            stored = store::verify(root, grant.revision).map_err(|_| "unavailable")?;
            (&stored, Visibility::Public)
        }
        Source::Companion(root, level) | Source::Local(root, level) => {
            stored = store::verify(root, grant.revision).map_err(|_| "unavailable")?;
            (&stored, level)
        }
        Source::Ephemeral(view, level) if view.revision == grant.revision => {
            view.validate().map_err(|_| "unavailable")?;
            (view, level)
        }
        _ => return Err("unavailable"),
    };
    let catalog = project::scoped(snapshot, clearance);
    let mut output = rank::search(&catalog, term, "read", limit);
    output["revision"] = json!(snapshot.revision);
    output["namespace"] = json!(namespace);
    Ok(output)
}

/// Export only the explicitly selected public IDs. Fail closed on partial selection.
pub fn export(root: &Path, revision: &str, ids: &BTreeSet<String>) -> Result<Value, &'static str> {
    if ids.is_empty() || ids.len() > 16 {
        return Err("invalid");
    }
    let _span = span("knowledge_export");
    if !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K6", root)
        || !crate::knowledge_service::switch::on("AETHYME_KNOWLEDGE_K4", root)
    {
        return Err("unavailable");
    }
    let snapshot = store::verify(root, revision).map_err(|_| "unavailable")?;
    let catalog = project::visible(&snapshot);
    let mut selected = Vec::new();
    for id in ids {
        let rows = rank::search(&catalog, id, "read", 16);
        let item = rows["citations"]
            .as_array()
            .and_then(|a| a.iter().find(|v| v["id"] == *id))
            .ok_or("unavailable")?;
        selected.push(item.clone());
    }
    let manifest = json!({"schema_version":1,"revision":revision,"sources":selected});
    let digest = format!("{:x}", Sha256::digest(manifest.to_string().as_bytes()));
    Ok(json!({"manifest":manifest,"sha256":digest}))
}

/// Accept only a projection still reproducible from the live public sources.
pub fn verify_export(root: &Path, bundle: &Value) -> Result<(), &'static str> {
    let manifest = &bundle["manifest"];
    let revision = manifest["revision"].as_str().ok_or("invalid")?;
    let ids = manifest["sources"]
        .as_array()
        .ok_or("invalid")?
        .iter()
        .map(|v| v["id"].as_str().map(str::to_owned).ok_or("invalid"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if export(root, revision, &ids)? == *bundle {
        Ok(())
    } else {
        Err("stale")
    }
}

#[cfg(test)]
#[test]
fn unavailable_grants_are_opaque() {
    assert!(resolve(&[], "private::ADR-42", 2).is_err());
    let missing = json!({"manifest":{"revision":"r","sources":[]}});
    assert!(verify_export(Path::new("."), &missing).is_err());
}
