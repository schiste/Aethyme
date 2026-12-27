//! Checking the record graph of a bundle.

use super::*;

fn source<'a>(
    value: &serde_json::Value,
    key: &str,
    sources: &'a BTreeMap<String, aethyme_contracts::experimental_v0::SourceSnapshot>,
) -> Result<&'a aethyme_contracts::experimental_v0::SourceSnapshot, RestoreError> {
    let name = text(value, key)?;
    sources
        .get(name)
        .ok_or_else(|| RestoreError::Missing(name.into()))
}

fn linked<'a>(
    value: &serde_json::Value,
    key: &str,
    records: &'a BTreeMap<String, serde_json::Value>,
    name: &str,
) -> Result<&'a serde_json::Value, RestoreError> {
    let id = text(value, key)?;
    let record = records
        .get(id)
        .ok_or_else(|| RestoreError::Missing(id.into()))?;
    if text(record, "schema")? != name {
        return Err(invalid("historical reference schema"));
    }
    Ok(record)
}

pub(super) fn check_graph(
    header: &Header,
    objects: &BTreeMap<String, Vec<u8>>,
) -> Result<(), RestoreError> {
    let mut sources = BTreeMap::new();
    let mut closure = BTreeSet::new();
    for name in &header.sources {
        let id = SourceSnapshotId::parse(name).map_err(|_| invalid("source identity"))?;
        let digest = ObjectDigest::of_snapshot(&id).hex();
        let bytes = objects
            .get(&digest)
            .ok_or_else(|| RestoreError::Missing(digest.clone()))?;
        let snapshot = archive::parse_manifest(bytes).ok_or_else(|| invalid("source manifest"))?;
        if snapshot.id() != id || snapshot.manifest_bytes() != *bytes {
            return Err(invalid("source manifest identity"));
        }
        closure.insert(digest);
        for entry in snapshot.entries() {
            let digest = ObjectDigest::from_bytes(*entry.content_sha256()).hex();
            if !objects.contains_key(&digest) {
                return Err(RestoreError::Missing(digest));
            }
            closure.insert(digest);
        }
        sources.insert(name.clone(), snapshot);
    }
    let mut records = BTreeMap::new();
    for reference in &header.records {
        let bytes = objects
            .get(&reference.object)
            .ok_or_else(|| RestoreError::Missing(reference.object.clone()))?;
        let value = record_value(bytes, reference)?;
        closure.insert(reference.object.clone());
        records.insert(reference.id.clone(), value);
    }
    for value in records.values() {
        match text(value, "schema")? {
            archive::RETAINED_SNAPSHOT_SCHEMA_NAME => {
                let snapshot = source(value, "snapshot", &sources)?;
                let content = snapshot.entries().iter().try_fold(0u64, |sum, entry| {
                    let digest = ObjectDigest::from_bytes(*entry.content_sha256()).hex();
                    sum.checked_add(objects[&digest].len() as u64)
                        .ok_or_else(|| invalid("source size overflow"))
                })?;
                if value["entry_count"].as_u64() != Some(snapshot.entries().len() as u64)
                    || text(value, "content_bytes")? != content.to_string()
                {
                    return Err(invalid("source record counts"));
                }
                let commit = archive::CommitOid::parse(text(&value["source"], "commit")?)?;
                let expected = match text(&value["source"], "object_format")? {
                    "sha1" => 40,
                    "sha256" => 64,
                    _ => return Err(invalid("Git provenance format")),
                };
                if commit.as_str().len() != expected
                    || text(&value["source"], "kind")? != "git_commit"
                {
                    return Err(invalid("Git provenance mapping"));
                }
            }
            archive::CONTRIBUTION_LINEAGE_SCHEMA_NAME => {
                source(value, "base", &sources)?;
                source(value, "result", &sources)?;
                let base = archive::CommitOid::parse(text(value, "base_commit")?)?;
                let result = archive::CommitOid::parse(text(value, "result_commit")?)?;
                let expected = match text(value, "object_format")? {
                    "sha1" => 40,
                    "sha256" => 64,
                    _ => return Err(invalid("lineage format")),
                };
                if base.as_str().len() != expected
                    || result.as_str().len() != expected
                    || value["first_parent_commits"].as_u64().is_none()
                {
                    return Err(invalid("lineage provenance"));
                }
            }
            capture::CAPTURE_RECEIPT_SCHEMA_NAME => {
                capture::OperationId::parse(text(value, "operation")?)
                    .map_err(|_| invalid("capture operation"))?;
                let lineage = linked(
                    value,
                    "contribution",
                    &records,
                    archive::CONTRIBUTION_LINEAGE_SCHEMA_NAME,
                )?;
                if text(value, "base")? != text(lineage, "base")?
                    || text(value, "result")? != text(lineage, "result")?
                {
                    return Err(invalid("capture lineage mapping"));
                }
                source(value, "base", &sources)?;
                source(value, "result", &sources)?;
                if !matches!(text(value, "status")?, "retained_local")
                    || !matches!(
                        text(value, "durability")?,
                        "local_durable" | "local_unverified"
                    )
                {
                    return Err(invalid("historical capture label"));
                }
            }
            context::CONTEXT_SCHEMA_NAME => {
                if text(value, "authority")? != context::CONTEXT_AUTHORITY
                    || text(value, "visibility")? != "local_project"
                {
                    return Err(RestoreError::Binding);
                }
                if value["query"]["analysis"]
                    .as_array()
                    .is_none_or(|a| !a.is_empty())
                {
                    return Err(RestoreError::Unsupported(
                        "referenced analysis evidence is outside this source-history profile"
                            .into(),
                    ));
                }
                if value["query"].get("source").is_some() {
                    source(&value["query"], "source", &sources)?;
                }
                let items = value["items"]
                    .as_array()
                    .ok_or_else(|| invalid("context items"))?;
                for item in items {
                    let lineage = linked(
                        item,
                        "contribution",
                        &records,
                        archive::CONTRIBUTION_LINEAGE_SCHEMA_NAME,
                    )?;
                    let receipt = linked(
                        item,
                        "receipt",
                        &records,
                        capture::CAPTURE_RECEIPT_SCHEMA_NAME,
                    )?;
                    if text(item, "base")? != text(lineage, "base")?
                        || text(item, "result")? != text(lineage, "result")?
                        || text(receipt, "contribution")? != text(item, "contribution")?
                    {
                        return Err(invalid("context lineage mapping"));
                    }
                    if let Some(carried) = item.get("brief") {
                        let brief = linked(carried, "record", &records, brief::BRIEF_SCHEMA_NAME)?;
                        if text(carried, "role")? != context::BRIEF_ROLE
                            || &carried["content"] != brief
                        {
                            return Err(invalid("context brief mapping"));
                        }
                    }
                    if let Some(omitted) = item.get("brief_omitted") {
                        linked(omitted, "record", &records, brief::BRIEF_SCHEMA_NAME)?;
                    }
                }
            }
            brief::BRIEF_SCHEMA_NAME => {}
            other => return Err(RestoreError::Unsupported(other.into())),
        }
    }
    if closure != objects.keys().cloned().collect() {
        return Err(invalid("unselected object payload"));
    }
    Ok(())
}
