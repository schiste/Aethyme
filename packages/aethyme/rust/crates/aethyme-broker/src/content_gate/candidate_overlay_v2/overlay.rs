//! Overlaying a candidate revision.

use super::*;

/// Reconstruct the candidate from an independently acquired, host-supplied
/// base snapshot, v1 change, and after projections. Only inline content states
/// are supported. The complete flag is a host assertion, not evidence. The
/// caller must obtain snapshot inputs with duplicate-safe parsing and protect
/// their authenticity, freshness, and publication boundary independently.
pub fn overlay(
    base: &Snapshot,
    change_json: &[u8],
    after: &[Item],
) -> Result<Snapshot, &'static str> {
    let change = parse_change(change_json)?;
    closed(
        &change,
        &[
            "schema",
            "change_id",
            "created_at",
            "origin",
            "base",
            "content_root",
            "site",
            "author",
            "entries",
            "extensions",
        ],
    )?;
    if change.get("extensions").is_some() {
        return Err("unsupported change extensions");
    }
    closed(&change["origin"], &["kind", "system", "ref"])?;
    closed(&change["base"], &["kind", "revision"])?;
    if let Some(site) = change.get("site") {
        closed(site, &["id", "base_url"])?;
    }
    if let Some(author) = change.get("author") {
        closed(author, &["id", "display_name", "kind"])?;
    }
    let kind = match base.base.kind {
        BaseKind::Git => "git",
        BaseKind::Opaque => "opaque",
    };
    if base.scope.is_empty()
        || base.site_id.is_empty()
        || base.base.revision.is_empty()
        || !base.complete
        || change["base"]["kind"] != kind
        || change["base"]["revision"] != base.base.revision
        || (change["origin"]["kind"] == "git" && kind != "git")
    {
        return Err("incomplete or mismatched base");
    }
    if change.get("site").is_some_and(|site| {
        site.get("id").is_some_and(|id| id != &base.site_id)
            || site
                .get("base_url")
                .is_some_and(|url| url.as_str() != base.site_base_url.as_deref())
    }) {
        return Err("site mismatch");
    }
    inventory(&base.items)?;
    inventory(after)?;
    // Enforce profile bounds and IDs before building maps.
    snapshot_digest(base)?;
    let mut current: BTreeMap<&str, &Item> = base
        .items
        .iter()
        .map(|i| (i.entity_id.as_str(), i))
        .collect();
    let mut projected: BTreeMap<&str, &Item> =
        after.iter().map(|i| (i.entity_id.as_str(), i)).collect();
    let entries = change["entries"].as_array().ok_or("invalid entries")?;
    if entries.len() > 100_000 {
        return Err("too many changes");
    }
    let (mut targets, mut consumed) = (BTreeSet::new(), BTreeSet::new());
    for entry in entries {
        closed(
            entry,
            &[
                "entity_id",
                "operation",
                "previous_entity_id",
                "media_type",
                "public_path",
                "metadata",
                "before",
                "after",
            ],
        )?;
        let id = entry["entity_id"].as_str().ok_or("invalid entity")?;
        if !targets.insert(id) {
            return Err("duplicate change entity");
        }
        let op = entry["operation"].as_str().ok_or("invalid operation")?;
        if op == "create" {
            continue;
        }
        let old_id = if op == "rename" {
            entry["previous_entity_id"]
                .as_str()
                .ok_or("missing previous identity")?
        } else {
            id
        };
        if !consumed.insert(old_id) {
            return Err("old identity consumed twice");
        }
        let old = current.remove(old_id).ok_or("old identity unavailable")?;
        state_matches(entry.get("before").ok_or("before state unavailable")?, old)?;
        if (op == "delete") != entry.get("after").is_none() {
            return Err("invalid after state");
        }
    }
    for entry in entries {
        if entry["operation"] == "delete" {
            continue;
        }
        let id = entry["entity_id"].as_str().ok_or("invalid entity")?;
        let item = projected.remove(id).ok_or("after projection unavailable")?;
        state_matches(entry.get("after").ok_or("after state unavailable")?, item)?;
        if entry["media_type"] != item.media_type
            || entry
                .get("public_path")
                .is_some_and(|path| path != &item.public_path)
            || current.insert(id, item).is_some()
        {
            return Err("after projection mismatch");
        }
    }
    if !projected.is_empty() {
        return Err("unexpected after projection");
    }
    let mut candidate = base.clone();
    candidate.items = current.into_values().cloned().collect();
    inventory(&candidate.items)?;
    snapshot_digest(&candidate)?;
    Ok(candidate)
}
