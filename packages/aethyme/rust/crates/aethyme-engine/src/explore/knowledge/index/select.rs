use super::*;
pub(super) struct Hit<'a> {
    pub path: &'a str,
    pub digest: Vec<u8>,
    pub first: u32,
    pub last: u32,
    pub historical: bool,
    pub duplicate: bool,
}

pub(super) fn best<'a>(
    db: &Connection,
    active: &BTreeMap<i64, &'a str>,
    q: &str,
) -> rusqlite::Result<Vec<Hit<'a>>> {
    let _span = span("knowledge_index_lookup");
    let lower = q.trim().to_lowercase();
    let words = lexical::terms(&lower);
    let mut parts: Vec<String> = words
        .iter()
        .filter(|w| w.chars().all(char::is_alphanumeric))
        .map(|w| format!("\"{w}\""))
        .collect();
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    if parts.len() > 1 {
        parts.push(format!("\"{}\"", lower.replace('"', "\"\"")));
    }
    let mut stmt = db.prepare(
        "SELECT bm25(terms,1,1,3,1),doc,first,last,historical,duplicate,docs.digest
        FROM terms JOIN sections ON terms.rowid=sections.id JOIN docs ON docs.id=sections.doc
        WHERE terms MATCH ? ORDER BY 1,doc,first",
    )?;
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rows = stmt.query([parts.join(" OR ")])?;
    while let Some(row) = rows.next()? {
        let doc: i64 = row.get(1)?;
        if let Some(&path) = active.get(&doc)
            && seen.insert(doc)
        {
            let quality = if path.split('/').any(|name| {
                matches!(
                    name,
                    "tests" | "fixtures" | "snapshots" | "spikes" | "plans" | "experiments"
                )
            }) {
                0.60
            } else if path.split('/').any(|name| {
                matches!(
                    name,
                    "guides" | "manual" | "reference" | "architecture" | "tutorials" | "how-to"
                )
            }) {
                1.20
            } else {
                1.0
            };
            hits.push((
                row.get::<_, f64>(0)? * quality,
                Hit {
                    path,
                    first: row.get(2)?,
                    last: row.get(3)?,
                    historical: row.get(4)?,
                    duplicate: row.get(5)?,
                    digest: row.get(6)?,
                },
            ));
        }
    }
    hits.sort_by(|(a, x), (b, y)| {
        x.historical
            .cmp(&y.historical)
            .then_with(|| a.total_cmp(b))
            .then_with(|| x.path.cmp(y.path))
    });
    Ok(hits
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|(_, hit)| hit)
        .collect())
}

pub(super) fn hydrate(c: &mut Catalog, scan: &mut native_scan::Scan, hit: Hit<'_>, text: &str) {
    // Reconstruct from the worktree. A repeated heading needs the original
    // anchor counter, so use the full producer in that case.
    let before = c.facts.len();
    let Some(offset) = hit.first.checked_sub(1) else {
        return;
    };
    if hit.last < hit.first || hit.last > text.len() as u32 + 1 {
        return;
    }
    if hit.duplicate {
        local::parse(c, scan, hit.path, text);
        let mut i = 0;
        c.facts.retain(|f| {
            i += 1;
            i <= before || f.item.start == hit.first
        });
    } else {
        let mut excerpt = String::new();
        for line in text
            .lines()
            .skip(offset as usize)
            .take((hit.last - offset) as usize)
        {
            excerpt.push_str(line);
            excerpt.push('\n');
        }
        local::parse(c, scan, hit.path, &excerpt);
        for f in &mut c.facts[before..] {
            f.item.start += offset;
            f.item.end += offset;
            if hit.historical {
                f.item.historical = true;
                f.state = "archived";
            }
        }
    }
}
