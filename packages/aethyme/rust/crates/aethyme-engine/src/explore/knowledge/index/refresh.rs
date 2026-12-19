use super::*;
type Map<'a> = BTreeMap<i64, &'a str>;
#[cfg(unix)]
fn stamp(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = p.symlink_metadata().ok()?;
    if !m.is_file() {
        return None;
    }
    Some(format!(
        "{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    ))
}
#[cfg(not(unix))]
fn stamp(_: &Path) -> Option<String> {
    None
}

pub(super) fn sync<'a>(
    db: &mut Connection,
    root: &Path,
    paths: &'a [String],
    deadline: Instant,
    s: &mut Stats,
) -> rusqlite::Result<Map<'a>> {
    let _span = span("knowledge_index_refresh");
    let key = Sha256::digest(root.as_os_str().as_encoded_bytes()).to_vec();
    let tx = db.transaction()?;
    let mut previous = tx
        .prepare("SELECT path,stamp,id FROM bindings WHERE root=?")?
        .query_map([&key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get::<_, String>(1)?, r.get::<_, i64>(2)?),
            ))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut active = Map::new();
    let mut scan = native_scan::Scan::default();
    for path in paths {
        if Instant::now() >= deadline {
            // Preserve unchecked bindings for the next refresh, but never
            // admit them to this query. Commit completed work before timeout.
            previous.clear();
            break;
        }
        s.checked += 1;
        let p = root.join(path);
        let Some(version) = stamp(&p) else { continue };
        if let Some((old, id)) = previous.get(path)
            && old == &version
        {
            active.insert(*id, path);
            previous.remove(path);
            s.reused += 1;
            continue;
        }
        let text = scan.read(root, path);
        s.refresh_bytes = scan.bytes_read;
        let Some(text) = text else { continue };
        if stamp(&p).as_ref() != Some(&version) {
            continue;
        }
        let id = insert(&tx, path, &text, s)?;
        active.insert(id, path);
        previous.remove(path);
        tx.execute(
            "INSERT OR REPLACE INTO bindings VALUES(?,?,?,?)",
            params![key, path, version, id],
        )?;
    }
    if !previous.is_empty() || s.built + s.shared > 0 {
        for path in previous.keys() {
            tx.execute(
                "DELETE FROM bindings WHERE root=? AND path=?",
                params![key, path],
            )?;
        }
        tx.execute("DELETE FROM terms WHERE rowid IN (SELECT id FROM sections WHERE doc NOT IN (SELECT id FROM bindings))",[])?;
        tx.execute(
            "DELETE FROM sections WHERE doc NOT IN (SELECT id FROM bindings)",
            [],
        )?;
        tx.execute(
            "DELETE FROM docs WHERE id NOT IN (SELECT id FROM bindings)",
            [],
        )?;
    }
    tx.commit()?;
    Ok(active)
}

fn insert(db: &Connection, path: &str, text: &str, s: &mut Stats) -> rusqlite::Result<i64> {
    let digest = Sha256::new()
        .chain_update(path)
        .chain_update([0])
        .chain_update(text)
        .finalize()
        .to_vec();
    if let Some(id) = db
        .query_row("SELECT id FROM docs WHERE digest=?", [&digest], |r| {
            r.get(0)
        })
        .optional()?
    {
        s.shared += 1;
        return Ok(id);
    }
    db.prepare_cached("INSERT INTO docs(digest) VALUES(?)")?
        .execute([digest])?;
    let id = db.last_insert_rowid();
    let title = text
        .lines()
        .find_map(|line| line.strip_prefix("# "))
        .unwrap_or("");
    let file = path.rsplit('/').next().unwrap_or(path);
    let mut bounds = db.prepare_cached(
        "INSERT INTO sections(doc,first,last,historical,duplicate) VALUES(?,?,?,?,?)",
    )?;
    let mut terms = db
        .prepare_cached("INSERT INTO terms(rowid,title,filename,heading,body) VALUES(?,?,?,?,?)")?;
    for item in aethyme_producers::native::discover(path, text)
        .into_iter()
        .filter(|i| i.kind != "inventory")
    {
        let heading = if item.title == path {
            ""
        } else {
            item.title.as_str()
        };
        let base = heading
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        bounds.execute(params![
            id,
            item.start,
            item.end,
            item.historical,
            item.anchor != base
        ])?;
        terms.execute(params![
            db.last_insert_rowid(),
            title,
            file,
            heading,
            item.text
        ])?;
    }
    s.built += 1;
    Ok(id)
}
