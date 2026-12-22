use super::*;
type Map<'a> = BTreeMap<i64, &'a str>;
fn stamp(p: &Path) -> Option<String> {
    #[cfg(unix)]
    {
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
    {
        let _ = p;
        None
    }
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
    let mut previous = db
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
    let mut pending = Vec::new();
    let mut bytes = 0;
    for path in paths {
        if Instant::now() >= deadline {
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
        previous.remove(path);
        let digest = super::digest(path, &text);
        let known = db
            .prepare_cached("SELECT id FROM docs WHERE digest=?")?
            .query_row([&digest[..]], |r| r.get::<_, i64>(0))
            .optional()?;
        let sections = known
            .is_none()
            .then(|| aethyme_producers::native::index_sections(path, &text));
        bytes += text.len();
        pending.push(Pending {
            path,
            version,
            digest,
            sections,
        });
        if pending.len() >= 32 || bytes >= 256 * 1024 {
            flush(db, root, &key, &mut pending, &mut active, s)?;
            bytes = 0;
        }
    }
    flush(db, root, &key, &mut pending, &mut active, s)?;
    if !previous.is_empty() || s.built + s.shared > 0 {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // A concurrent refresh may already have rebound a removed file.
        for (path, (version, id)) in previous {
            tx.execute(
                "DELETE FROM bindings WHERE root=? AND path=? AND stamp=? AND id=?",
                params![key, path, version, id],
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
        tx.commit()?;
    }
    Ok(active)
}

struct Pending<'a> {
    path: &'a str,
    version: String,
    digest: [u8; 32],
    sections: Option<Vec<Item>>,
}

fn flush<'a>(
    db: &mut Connection,
    root: &Path,
    key: &[u8],
    pending: &mut Vec<Pending<'a>>,
    active: &mut Map<'a>,
    s: &mut Stats,
) -> rusqlite::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let _span = span("knowledge_index_publish");
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for item in pending.drain(..) {
        let path = item.path;
        if stamp(&root.join(path)).as_ref() != Some(&item.version) {
            continue;
        }
        let current = tx
            .prepare_cached("SELECT id FROM docs WHERE digest=?")?
            .query_row([&item.digest[..]], |r| r.get::<_, i64>(0))
            .optional()?;
        let id = if let Some(id) = current {
            s.shared += 1;
            id
        } else if let Some(sections) = item.sections {
            insert(&tx, path, &item.digest, sections, s)?
        } else {
            continue;
        };
        active.insert(id, path);
        tx.prepare_cached("INSERT INTO bindings VALUES(?,?,?,?) ON CONFLICT(root,path) DO UPDATE SET stamp=excluded.stamp,id=excluded.id WHERE stamp!=excluded.stamp OR id!=excluded.id")?.execute(params![key,path,item.version,id])?;
    }
    tx.commit()?;
    s.publications += 1;
    Ok(())
}

fn insert(
    db: &Connection,
    path: &str,
    digest: &[u8],
    sections: Vec<Item>,
    s: &mut Stats,
) -> rusqlite::Result<i64> {
    db.prepare_cached("INSERT INTO docs(digest) VALUES(?)")?
        .execute([digest])?;
    let id = db.last_insert_rowid();
    let title = sections
        .iter()
        .find_map(|i| i.text.lines().next()?.strip_prefix("# ").map(str::to_owned))
        .unwrap_or_default();
    let file = path.rsplit('/').next().unwrap_or(path);
    let mut bounds = db.prepare_cached(
        "INSERT INTO sections(doc,first,last,historical,duplicate) VALUES(?,?,?,?,?)",
    )?;
    let mut terms = db
        .prepare_cached("INSERT INTO terms(rowid,title,filename,heading,body) VALUES(?,?,?,?,?)")?;
    for item in sections {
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
