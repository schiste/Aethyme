use super::*;
pub(super) struct Hit<'a> {
    pub path: &'a str,
    pub digest: Vec<u8>,
    pub first: u32,
    pub last: u32,
    pub historical: bool,
    pub duplicate: bool,
    pub related: Option<(u32, u32, bool)>,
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
    // FTS rank is negative. Stream the postings instead of sorting every
    // matching row (including rows belonging to other worktrees) in SQLite.
    let mut stmt = db.prepare_cached(
        "SELECT doc,first,last,historical,duplicate,bm25(terms,1,1,3,1)
         FROM terms JOIN sections ON terms.rowid=sections.id WHERE terms MATCH ?",
    )?;
    let mut scores = BTreeMap::<i64, [(f64, u32, u32, bool, bool); 2]>::new();
    let mut rows = stmt.query([parts.join(" OR ")])?;
    while let Some(row) = rows.next()? {
        let doc: i64 = row.get(0)?;
        if !active.contains_key(&doc) {
            continue;
        }
        let pair = scores.entry(doc).or_default();
        let score: f64 = row.get(5)?;
        if score > pair[1].0 {
            continue;
        }
        let entry = (score, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?);
        if entry < pair[0] {
            pair[1] = pair[0];
            pair[0] = entry
        } else if entry < pair[1] {
            pair[1] = entry
        }
    }
    let mut hits = Vec::new();
    for (doc, pair) in scores {
        let path = active[&doc];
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
        let (score, first, last, historical, duplicate) = pair[0];
        let other = pair[1];
        hits.push((
            historical,
            score * quality,
            doc,
            first,
            last,
            duplicate,
            other,
        ));
    }
    hits.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| active[&a.2].cmp(active[&b.2]))
    });
    let mut lookup = db.prepare_cached("SELECT digest FROM docs WHERE id=?")?;
    let mut out = Vec::new();
    for (historical, _, doc, first, last, duplicate, other) in hits.into_iter().take(MAX_CANDIDATES)
    {
        let Some(digest) = lookup.query_row([doc], |r| r.get(0)).optional()? else {
            continue;
        };
        out.push(Hit {
            path: active[&doc],
            digest,
            first,
            last,
            historical,
            duplicate,
            related: if other.1 > 0 {
                Some((other.1, other.2, other.4))
            } else {
                None
            },
        });
    }
    Ok(out)
}

pub(super) fn project_hit(
    c: &mut Catalog,
    scan: &mut native_scan::Scan,
    hit: Hit<'_>,
    text: &str,
    q: &str,
) {
    let before = c.facts.len();
    let other = hit.related;
    let path = hit.path;
    let historical = hit.historical;
    hydrate(c, scan, hit, text);
    if c.facts.len() != before + 1 {
        return;
    }
    let item = &c.facts[before].item;
    if item.text.len() > 140 || item.title.eq_ignore_ascii_case(q) {
        return;
    }
    if let Some((first, last, false)) = other {
        // A heading with no substantive text can displace an actionable
        // passage in the same file. Keep exact titles and literal matches.
        let words = lexical::terms(q);
        let a = lexical::score(item, q, &words, scan);
        if a >= 40 {
            return;
        }
        hydrate(
            c,
            scan,
            Hit {
                path,
                digest: Vec::new(),
                first,
                last,
                historical,
                duplicate: false,
                related: None,
            },
            text,
        );
        if c.facts.len() == before + 2
            && lexical::score(&c.facts[before + 1].item, q, &words, scan) > a
        {
            c.facts.swap(before, before + 1);
        }
        c.facts.truncate(before + 1);
    }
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
