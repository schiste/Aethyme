use super::*;

pub(super) fn fixture(root: &Path, scenario: Scenario) -> io::Result<()> {
    let mut old = match scenario {
        Scenario::Fresh => serde_json::json!({}),
        Scenario::MixedPair => {
            serde_json::json!({"aethyme":"previous","aethyme-engine-cli":"mixed"})
        }
        _ => {
            serde_json::json!({"aethyme":"previous","aethyme-engine-cli":"previous","cache":"opaque previous format","skill":"previous","hook":"previous","mcp":"previous","consumer":"previous"})
        }
    };
    if scenario == Scenario::OldSession {
        old["session_pin"] = serde_json::json!("previous");
    }
    fs::write(root.join("current"), serde_json::to_vec(&old)?)?;
    for (name, value) in [
        ("identity", "session-17"),
        ("evidence", "benchmark"),
        ("dirty", "unsaved edit"),
        ("unknown", "other application"),
    ] {
        fs::write(root.join(name), value)?;
    }
    let dir = root.join(".aethyme/knowledge");
    fs::create_dir_all(&dir)?;
    let row = concat!(
        r#"{"governance":{"policy":{"denied":[],"visibility":"internal"}},"links":[],"node":{"id":"domain_a_0123456789","kind":"domain","layer":"intent","partial":false}}"#,
        "\n"
    );
    let hash = digest(row.as_bytes());
    fs::write(dir.join(format!("{hash}.jsonl")), row)?;
    let manifest = serde_json::json!({"requests":{},"schema_version":VERSION,"shards":{"domain_a_0123456789":hash}});
    fs::write(dir.join("manifest.json"), format!("{manifest}\n"))
}

pub(super) fn inventory(root: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    for name in ["identity", "evidence", "dirty", "unknown"] {
        files.insert(name.into(), read(root, name)?);
    }
    for entry in fs::read_dir(root.join(".aethyme/knowledge"))? {
        let name = format!(
            ".aethyme/knowledge/{}",
            entry?.file_name().to_string_lossy()
        );
        files.insert(name.clone(), read(root, &name)?);
    }
    Ok(files)
}

pub(super) fn read(root: &Path, name: &str) -> io::Result<Vec<u8>> {
    let path = root.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(io::Error::other("invalid fixture file"));
    }
    fs::read(path)
}

pub(super) fn publish(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut stage = tempfile::NamedTempFile::new_in(root)?;
    stage.write_all(bytes)?;
    stage.as_file().sync_all()?;
    if name == "current" {
        stage.persist(root.join(name))?;
    } else {
        stage.persist_noclobber(root.join(name))?;
    }
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Ok(())
}
