//! Explicit trusted-local search only. One snapshot and one Git discovery
//! per request. No index, query or result state survives in process.
use super::*;
const MAX_BATCH: usize = 8;
const _: () = assert!(MAX_BATCH <= 8 && MAX_BATCH > 0);

pub(crate) fn run(root: &Path, request: &str, limit: usize, native: bool) -> Result<Value, String> {
    let start = Instant::now();
    if std::env::var("AETHYME_KNOWLEDGE_K4").as_deref() != Ok("1")
        || !native
        || !matches!(
            std::env::var("AETHYME_KNOWLEDGE_K4_INDEX").as_deref(),
            Ok("1" | "tracked")
        )
    {
        return Err("batch requires local indexed discovery".into());
    }
    let questions = parse(request, limit)?;
    let _span = span("knowledge_batch");
    let deadline = start + Duration::from_secs(2);
    let snapshot = {
        let _span = span("knowledge_snapshot");
        store::load(root).map_err(|_| "invalid snapshot, verify or rebuild")?
    };
    let mut c = project::visible(&snapshot);
    let declared = c.facts.len();
    let mut setup = Stats::default();
    let mut paths = Vec::new();
    let view =
        prepare(root, &c, deadline, &mut setup, &mut paths).ok_or("document index unavailable")?;
    let mut results = Vec::new();
    let mut read = 0;
    for question in &questions {
        if Instant::now() >= deadline {
            break;
        }
        c.facts.truncate(declared);
        let mut stats = Stats::default();
        let t = Instant::now();
        if view
            .retrieve(&mut c, question, deadline, &mut stats)
            .is_none()
        {
            break;
        }
        let mut result = rank::search(&c, question, "search", limit);
        result["observability"] = json!({"native_scan":c.scan,"query_us":stats.query_us,"parse_us":stats.parse_us,"duration_us":t.elapsed().as_micros(),"incomplete":true});
        read += c.scan.bytes_read;
        result["advisory_only"] = json!(true);
        results.push(result);
    }
    Ok(
        json!({"schema_version":1,"operation":"search-batch","revision":snapshot.revision,"advisory_only":true,
 "requested":questions.len(),"completed":results.len(),"results":results,
 "observability":{"cache":"documents_v1","document_index":setup,"incomplete":true,"bytes_read":read,"duration_us":start.elapsed().as_micros()}}),
    )
}
fn parse(request: &str, limit: usize) -> Result<Vec<String>, String> {
    if request.len() > 16384 || !(1..=8).contains(&limit) {
        return Err("invalid batch size".into());
    }
    let qs: Vec<String> =
        serde_json::from_str(request).map_err(|_| "expected a JSON array of questions")?;
    if !(1..=MAX_BATCH).contains(&qs.len())
        || qs.iter().any(|q| q.trim().is_empty() || q.len() > 2048)
    {
        return Err("expected 1 to 8 nonempty questions of at most 2048 bytes each".into());
    }
    Ok(qs)
}
#[test]
fn reject_empty_oversized_and_untyped_batches() {
    for request in ["[]", "[1]", "[\" \"]", "{}", "null"] {
        assert!(parse(request, 1).is_err());
    }
    assert!(parse(&json!(vec!["x"; 9]).to_string(), 1).is_err());
    assert!(parse("[\"a\"]", 9).is_err());
    assert_eq!(parse("[\"a\",\"a\"]", 5).unwrap(), ["a", "a"]);
}

#[test]
#[cfg(unix)]
fn prepared_view_reuses_publications_but_skips_changed_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_path_buf();
    let paths: Vec<_> = (0..35).map(|id| format!("guide-{id}.md")).collect();
    for path in &paths {
        std::fs::write(base.join(path), "# Overview\nAlmandine.").unwrap();
    }
    let mut db = Connection::open_in_memory().unwrap();
    schema::init(&db).unwrap();
    let mut setup = Stats::default();
    let end = Instant::now() + Duration::from_secs(8);
    let active = refresh::sync(&mut db, &base, &paths, end, &mut setup).unwrap();
    assert_eq!((setup.built, setup.publications), (35, 2));
    let view = Prepared {
        db,
        base,
        active,
        count: paths.len(),
        incomplete: false,
    };
    let mut c = Catalog::default();
    view.retrieve(&mut c, "Almandine", end, &mut Stats::default())
        .unwrap();
    assert_eq!(c.facts.len(), MAX_CANDIDATES);
    let path = c.facts[0].item.path.clone();
    std::fs::write(view.base.join(&path), "# Overview\nMoonstone.").unwrap();
    c.facts.clear();
    let mut stats = Stats::default();
    view.retrieve(&mut c, "Almandine", end, &mut stats).unwrap();
    assert!(stats.partial);
    assert_eq!(c.facts.len(), MAX_CANDIDATES - 1);
    assert!(c.facts.iter().all(|f| f.item.path != path));
}
